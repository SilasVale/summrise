//! The broker supervisor: the child process, its HTTP surface, health and session bookkeeping.
//!
//! Split out of `capabilities::browser::broker` as a pure move.

use super::client::*;
use super::*;

/// How the device obtains a broker. Production spawns its own executable; tests inject a mock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowseMode {
    Off,
    Shadow,
    On,
}

impl BrowseMode {
    pub(in crate::capabilities::browser) fn from_env() -> Self {
        match std::env::var(BROWSE_BROKER_ENV).unwrap_or_default().trim() {
            "shadow" => Self::Shadow,
            "on" => Self::On,
            // The default is deliberately the legacy path: a flag nobody set changes nothing.
            _ => Self::Off,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Shadow => "shadow",
            Self::On => "on",
        }
    }
}

/// The `browse` object added to `GET /api/health`. An unreachable broker is a reported fact, not a
/// failed health probe: the rest of the document is always built from the state store as before.
#[derive(Clone, Debug, Serialize)]
pub struct BrowseHealth {
    pub mode: &'static str,
    pub state: String,
    pub pid: Option<u32>,
    pub rss_mb: Option<f64>,
    pub contexts: usize,
    pub pages: usize,
    pub last_error: Option<String>,
}

/// The last health facts the broker reported, mirrored so a health probe never has to wait on a
/// tool call's mutex or fail when the child is gone.
#[derive(Clone, Debug)]
pub(in crate::capabilities::browser) struct BrokerStatus {
    pub(in crate::capabilities::browser) state: String,
    pub(in crate::capabilities::browser) pid: Option<u32>,
    pub(in crate::capabilities::browser) rss_mb: Option<f64>,
    pub(in crate::capabilities::browser) contexts: usize,
    pub(in crate::capabilities::browser) pages: usize,
    pub(in crate::capabilities::browser) last_error: Option<String>,
}

impl Default for BrokerStatus {
    fn default() -> Self {
        Self {
            state: "stopped".into(),
            pid: None,
            rss_mb: None,
            contexts: 0,
            pages: 0,
            last_error: None,
        }
    }
}

/// One live broker: the loopback URL, its token, and the child when this device spawned it.
pub(in crate::capabilities::browser) struct BrokerInstance {
    pub(in crate::capabilities::browser) base: String,
    pub(in crate::capabilities::browser) token: String,
    pub(in crate::capabilities::browser) child: Option<TokioChild>,
    pub(in crate::capabilities::browser) pid: Option<u32>,
}

/// A target as the adapter remembers it between tool calls. The broker's §2 contract has no
/// "list tabs" endpoint, so `browser.list` is answered from the sessions this adapter opened and
/// verified against the broker's `GET /health` (the `pages` count). The response shape is the
/// legacy one; no acceptance selector sees a difference.
#[derive(Clone)]
pub(in crate::capabilities::browser) struct BrokerTarget {
    pub(in crate::capabilities::browser) title: String,
    pub(in crate::capabilities::browser) url: String,
}

/// Owns the broker child, its token, the session map and the health mirror.
pub(in crate::capabilities::browser) struct BrokerSupervisor {
    pub(in crate::capabilities::browser) mode: BrowseMode,
    pub(in crate::capabilities::browser) launch: BrokerLaunch,
    pub(in crate::capabilities::browser) token: String,
    pub(in crate::capabilities::browser) client: reqwest::Client,
    pub(in crate::capabilities::browser) instance: tokio::sync::Mutex<Option<BrokerInstance>>,
    pub(in crate::capabilities::browser) status: Mutex<BrokerStatus>,
    /// MCP transaction/session id → the broker sessions (and therefore target ids) it owns.
    pub(in crate::capabilities::browser) sessions: Mutex<HashMap<String, Vec<String>>>,
    pub(in crate::capabilities::browser) targets: Mutex<HashMap<String, BrokerTarget>>,
    /// Broker session id → the capability `/session/open` minted for it. Every later request on
    /// that session carries this value in `x-summrise-browse-capability`.
    pub(in crate::capabilities::browser) capabilities: Mutex<HashMap<String, String>>,
    /// One restart per device boot, as in the broker's crash policy.
    pub(in crate::capabilities::browser) restarts: AtomicU64,
}

impl BrokerSupervisor {
    pub(in crate::capabilities::browser) fn new(
        data: &Path,
        install: &Path,
        mode: BrowseMode,
    ) -> Self {
        let mut bytes = [0u8; 32];
        OsRng.fill_bytes(&mut bytes);
        let token = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let client = reqwest::Client::builder()
            .timeout(BROKER_REQUEST_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            mode,
            launch: BrokerLaunch::Spawn {
                data: data.to_owned(),
                install: install.to_owned(),
            },
            token,
            client,
            instance: tokio::sync::Mutex::new(None),
            status: Mutex::new(BrokerStatus::default()),
            sessions: Mutex::new(HashMap::new()),
            targets: Mutex::new(HashMap::new()),
            capabilities: Mutex::new(HashMap::new()),
            restarts: AtomicU64::new(0),
        }
    }

    pub(in crate::capabilities::browser) fn from_env(data: &Path, install: &Path) -> Self {
        Self::new(data, install, BrowseMode::from_env())
    }

    #[cfg(test)]
    pub(in crate::capabilities::browser) fn off(data: &Path) -> Self {
        Self::new(data, data, BrowseMode::Off)
    }

    #[cfg(test)]
    pub(in crate::capabilities::browser) fn external(
        data: &Path,
        mode: BrowseMode,
        candidates: Vec<(String, String)>,
    ) -> Self {
        let mut supervisor = Self::new(data, data, mode);
        supervisor.launch = BrokerLaunch::External {
            candidates: Mutex::new(candidates.into_iter().collect()),
        };
        supervisor
    }

    pub(in crate::capabilities::browser) fn set_status(
        &self,
        change: impl FnOnce(&mut BrokerStatus),
    ) {
        let mut status = self.status.lock().expect("the broker status mirror");
        change(&mut status);
    }
}

impl BrokerSupervisor {
    /// Refresh the health mirror from the broker's own `GET /health`. This is also the `shadow`
    /// prewarm: a first health poll starts the broker even though no tool has been routed yet.
    pub(in crate::capabilities::browser) async fn refresh_health(&self) -> Result<(), BrokerError> {
        let guard = self.instance().await?;
        let instance = guard.as_ref().expect("instance() installed a broker");
        let url = format!("{}/health", instance.base);
        let response = self
            .client
            .get(url)
            .header(BROKER_HEADER, &instance.token)
            .timeout(BROKER_HEALTH_TIMEOUT)
            .send()
            .await
            .map_err(BrokerError::transport)?;
        if !response.status().is_success() {
            return Err(BrokerError::fatal(format!(
                "broker health http_{}",
                response.status().as_u16()
            )));
        }
        let body = response.text().await.map_err(BrokerError::transport)?;
        let value: Value = serde_json::from_str(&body)
            .map_err(|error| BrokerError::fatal(format!("broker health is not JSON: {error}")))?;
        let state = value
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("ready")
            .to_owned();
        let rss_mb = value.get("rss_mb").and_then(Value::as_f64);
        // The broker names its own pid in `/health`; prefer it over the child handle, which is
        // absent for an externally supplied (test) broker and may already be reaped here.
        let pid = value
            .get("pid")
            .and_then(Value::as_u64)
            .map(|pid| pid as u32)
            .or(instance.pid);
        let contexts = value.get("contexts").and_then(Value::as_u64).unwrap_or(0) as usize;
        let pages = value.get("pages").and_then(Value::as_u64).unwrap_or(0) as usize;
        let last_error = value
            .get("last_error")
            .and_then(Value::as_str)
            .map(str::to_owned);
        self.set_status(|status| {
            status.state = state;
            status.pid = pid;
            status.rss_mb = rss_mb;
            status.contexts = contexts;
            status.pages = pages;
            status.last_error = last_error;
        });
        Ok(())
    }

    /// The health object for `/api/health`. Never returns an error: an unreachable broker is a
    /// `"unavailable"` state with the reason in `last_error`.
    pub async fn health(&self) -> BrowseHealth {
        if self.mode == BrowseMode::Off {
            return BrowseHealth {
                mode: self.mode.as_str(),
                state: "off".into(),
                pid: None,
                rss_mb: None,
                contexts: 0,
                pages: 0,
                last_error: None,
            };
        }
        if let Err(error) = self.refresh_health().await {
            self.set_status(|status| {
                status.state = "unavailable".into();
                status.last_error = Some(error.to_string());
            });
        }
        let status = self
            .status
            .lock()
            .expect("the broker status mirror")
            .clone();
        BrowseHealth {
            mode: self.mode.as_str(),
            state: status.state,
            pid: status.pid,
            rss_mb: status.rss_mb,
            contexts: status.contexts,
            pages: status.pages,
            last_error: status.last_error,
        }
    }

    /// The orderly stop: drain every MCP session, ask the broker to exit, then kill the child.
    pub(in crate::capabilities::browser) async fn shutdown(&self) {
        if self.mode == BrowseMode::Off {
            return;
        }
        let owners: Vec<String> = self
            .sessions
            .lock()
            .expect("the broker session map")
            .keys()
            .cloned()
            .collect();
        for owner in owners {
            self.close_owner(&owner).await;
        }
        let _ = self
            .request(reqwest::Method::POST, "/shutdown", Some(json!({})), false)
            .await;
        self.kill();
    }

    /// The synchronous backstop used from `Drop`, where no runtime or await is available.
    pub(in crate::capabilities::browser) fn kill(&self) {
        if let Ok(mut guard) = self.instance.try_lock() {
            if let Some(instance) = guard.as_mut() {
                if let Some(child) = instance.child.as_mut() {
                    let _ = child.start_kill();
                }
            }
            *guard = None;
        }
        self.set_status(|status| {
            status.state = "stopped".into();
        });
        self.sessions
            .lock()
            .expect("the broker session map")
            .clear();
        self.targets.lock().expect("the broker target map").clear();
        self.capabilities
            .lock()
            .expect("the broker capability map")
            .clear();
    }
}

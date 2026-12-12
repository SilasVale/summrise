//! The broker supervisor: the child process, its HTTP surface, health and session bookkeeping.
//!
//! Split out of `capabilities::browser::broker` as a pure move.

use super::super::tools::refused;
use super::client::*;
use super::*;
use crate::mcp::{parse, ToolError};
use serde_json::Map;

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

    pub(in crate::capabilities::browser) async fn spawn(
        &self,
    ) -> Result<BrokerInstance, BrokerError> {
        match &self.launch {
            #[cfg(test)]
            BrokerLaunch::External { candidates } => {
                let mut queue = candidates.lock().expect("the mock broker queue");
                let (base, token) = queue.pop_front().ok_or_else(|| {
                    BrokerError::fatal("browser_broker_start_failed: mock broker exhausted")
                })?;
                Ok(BrokerInstance {
                    base,
                    token,
                    child: None,
                    pid: None,
                })
            }
            BrokerLaunch::Spawn { data, install } => {
                let executable = std::env::current_exe().map_err(|error| {
                    BrokerError::fatal(format!("browser_broker_start_failed: {error}"))
                })?;
                let mut child = TokioCommand::new(executable)
                    .args(broker_args(data, install))
                    .env(BROWSE_TOKEN_ENV, &self.token)
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .kill_on_drop(true)
                    .spawn()
                    .map_err(|error| {
                        BrokerError::fatal(format!("browser_broker_start_failed: {error}"))
                    })?;
                let pid = child.id();
                let stdout = child.stdout.take().ok_or_else(|| {
                    BrokerError::fatal("browser_broker_start_failed: no stdout pipe")
                })?;
                let mut reader = BufReader::new(stdout);
                let outcome =
                    tokio::time::timeout(BROKER_READY_TIMEOUT, read_ready_line(&mut reader)).await;
                let port = match outcome {
                    Ok(Ok(port)) => port,
                    Ok(Err(error)) => {
                        let _ = child.start_kill();
                        return Err(error);
                    }
                    Err(_) => {
                        let _ = child.start_kill();
                        return Err(BrokerError::fatal(
                            "browser_broker_start_failed: ready line timed out",
                        ));
                    }
                };
                self.set_status(|status| {
                    status.state = "ready".into();
                    status.pid = pid;
                    status.last_error = None;
                });
                Ok(BrokerInstance {
                    base: format!("http://127.0.0.1:{port}"),
                    token: self.token.clone(),
                    child: Some(child),
                    pid,
                })
            }
        }
    }

    /// The single live instance, starting it on demand. In `shadow` this is the prewarm; in `on`
    /// it is also the first tool call's connection.
    pub(in crate::capabilities::browser) async fn instance(
        &self,
    ) -> Result<tokio::sync::MutexGuard<'_, Option<BrokerInstance>>, BrokerError> {
        let mut guard = self.instance.lock().await;
        if guard.is_none() {
            self.set_status(|status| {
                status.state = "starting".into();
                status.last_error = None;
            });
            match self.spawn().await {
                Ok(instance) => *guard = Some(instance),
                Err(error) => {
                    self.set_status(|status| {
                        status.state = "unavailable".into();
                        status.last_error = Some(error.to_string());
                    });
                    return Err(error);
                }
            }
        }
        Ok(guard)
    }

    /// POST/GET one §2 endpoint. A transport failure may replace the broker once; an HTTP answer is
    /// always returned to the caller as an error rather than triggering another process.
    pub(in crate::capabilities::browser) async fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
        allow_restart: bool,
    ) -> Result<Value, BrokerError> {
        let mut attempt = 0u32;
        loop {
            let mut guard = self.instance().await?;
            let instance = guard.as_ref().expect("instance() installed a broker");
            let url = format!("{}{}", instance.base, path);
            let mut request = self
                .client
                .request(method.clone(), url)
                .header(BROKER_HEADER, &instance.token);
            // `/session/open` is the one route without a capability; every other session route is
            // gated by the capability the broker minted for that exact session. Look it up by path
            // so all callers (navigate, eval, screenshot, close, the end-path close) are covered.
            if let Some(sid) = path
                .strip_prefix("/session/")
                .and_then(|rest| rest.split('/').next())
                .filter(|sid| *sid != "open")
            {
                if let Some(capability) = self
                    .capabilities
                    .lock()
                    .expect("the broker capability map")
                    .get(sid)
                    .cloned()
                {
                    request = request.header(BROKER_CAPABILITY_HEADER, capability);
                }
            }
            if let Some(body) = &body {
                // reqwest is built without its `json` feature in this crate; the wire is still
                // JSON, encoded here and parsed from `text()` below.
                let encoded = serde_json::to_string(body).map_err(|error| {
                    BrokerError::fatal(format!("broker request is not JSON: {error}"))
                })?;
                request = request
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .body(encoded);
            }
            let response = request.send().await.map_err(BrokerError::transport);
            match response {
                Ok(response) => {
                    let code = response.status();
                    let text = response.text().await.map_err(BrokerError::transport)?;
                    if !code.is_success() {
                        let parsed = serde_json::from_str::<Value>(&text).ok();
                        let detail = parsed
                            .as_ref()
                            .and_then(|value| value.get("error"))
                            .and_then(|value| {
                                value.get("code").and_then(Value::as_str).map(|code| {
                                    let message = value
                                        .get("message")
                                        .and_then(Value::as_str)
                                        .unwrap_or("broker request failed");
                                    format!("{code}: {message}")
                                })
                            })
                            .unwrap_or_else(|| format!("http_{}", code.as_u16()));
                        return Err(BrokerError::fatal(detail));
                    }
                    if text.trim().is_empty() {
                        return Ok(Value::Null);
                    }
                    return serde_json::from_str(&text).map_err(|error| {
                        BrokerError::fatal(format!("broker returned invalid JSON: {error}"))
                    });
                }
                Err(error) => {
                    if !error.retryable
                        || !allow_restart
                        || attempt > 0
                        || self.restarts.load(Ordering::SeqCst) > 0
                    {
                        self.set_status(|status| {
                            status.state = "unavailable".into();
                            status.last_error = Some(error.to_string());
                        });
                        return Err(error);
                    }
                    // Count only restarts actually performed, so this field means "one restart
                    // used" rather than "one failure seen".
                    self.restarts.fetch_add(1, Ordering::SeqCst);
                    attempt += 1;
                    self.set_status(|status| {
                        status.state = "restarting".into();
                        status.last_error = Some(error.to_string());
                    });
                    if let Some(instance) = guard.as_mut() {
                        if let Some(child) = instance.child.as_mut() {
                            let _ = child.start_kill();
                        }
                    }
                    *guard = None;
                }
            }
        }
    }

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

    pub(in crate::capabilities::browser) fn owner_key(session: Option<&str>) -> String {
        session.unwrap_or("machine").to_owned()
    }

    /// Best-effort "session ended" cleanup. A fresh MCP session id means the previous one is gone;
    /// its broker contexts are closed before the new one is opened. `machine` (no transaction) is
    /// deliberately kept: unrelated calls without a session must not reap each other's pages.
    pub(in crate::capabilities::browser) async fn prune_owners(&self, keep: &str) {
        let stale: Vec<String> = self
            .sessions
            .lock()
            .expect("the broker session map")
            .keys()
            .filter(|owner| owner.as_str() != keep && owner.as_str() != "machine")
            .cloned()
            .collect();
        for owner in stale {
            self.close_owner(&owner).await;
        }
    }

    /// Close every broker context an MCP session owns.
    ///
    /// This is the session-end hook. The MCP service calls it from `txn.commit`/`txn.abort`, the
    /// idle-transaction reaper and terminal-session close, so cleanup does not wait for a later
    /// `browser.*` call (which, with the four-context cap, could be refused). `browser.shutdown`
    /// and the stale-owner prune above remain additional callers.
    pub async fn close_session(&self, session: &str) {
        self.close_owner(session).await;
    }

    pub(in crate::capabilities::browser) async fn close_owner(&self, owner: &str) {
        let targets: Vec<String> = self
            .sessions
            .lock()
            .expect("the broker session map")
            .remove(owner)
            .unwrap_or_default();
        for target in targets {
            // Send the close while the capability is still on file: `/session/:sid/close` is gated
            // by the capability minted at open, so forgetting it first would turn cleanup into a
            // 404 and leak the broker context. Forget it only after the request is on the wire.
            let _ = self
                .request(
                    reqwest::Method::POST,
                    &format!("/session/{target}/close"),
                    Some(json!({})),
                    false,
                )
                .await;
            self.targets
                .lock()
                .expect("the broker target map")
                .remove(&target);
            self.capabilities
                .lock()
                .expect("the broker capability map")
                .remove(&target);
        }
    }

    pub(in crate::capabilities::browser) fn remember(
        &self,
        owner: &str,
        target: &str,
        url: &str,
        title: &str,
    ) {
        self.sessions
            .lock()
            .expect("the broker session map")
            .entry(owner.to_owned())
            .or_default()
            .push(target.to_owned());
        self.targets.lock().expect("the broker target map").insert(
            target.to_owned(),
            BrokerTarget {
                title: title.to_owned(),
                url: url.to_owned(),
            },
        );
    }

    pub(in crate::capabilities::browser) fn knows(&self, target: &str) -> bool {
        self.targets
            .lock()
            .expect("the broker target map")
            .contains_key(target)
    }

    /// Map one `browser.*` tool onto the §2 endpoints, preserving every response shape the legacy
    /// path produced. `browser.cast` is intentionally absent (the broker has no cast endpoint); the
    /// caller refuses it in `on` mode rather than starting a second, legacy Chrome.
    pub(in crate::capabilities::browser) async fn call_tool(
        &self,
        session: Option<&str>,
        tool: &str,
        arguments: Map<String, Value>,
    ) -> Result<String, ToolError> {
        let owner = Self::owner_key(session);
        let invalid_target = || {
            ToolError::Refused(format!(
                "{tool}: the target is not an open page in this browser; use browser.list"
            ))
        };
        match tool {
            "browser.list" => {
                // GET /health is the only broker-side page observable in §2. It both proves reachability
                // and supplies the count; the rows themselves are the sessions this adapter opened.
                self.refresh_health()
                    .await
                    .map_err(|error| refused(tool, error))?;
                // The adapter's target map is a HashMap: pin the row order by target id so callers
                // can compare `browser.list` arrays across processes and restarts.
                let mut targets: Vec<(String, BrokerTarget)> = self
                    .targets
                    .lock()
                    .expect("the broker target map")
                    .iter()
                    .map(|(id, target)| (id.clone(), target.clone()))
                    .collect();
                targets.sort_by(|a, b| a.0.cmp(&b.0));
                let rows: Vec<Value> = targets
                    .iter()
                    .map(|(id, target)| {
                        json!({
                            "id": id,
                            "title": target.title,
                            "url": target.url,
                            "type": "page",
                        })
                    })
                    .collect();
                Ok(Value::Array(rows).to_string())
            }
            "browser.open" => {
                let arguments: BrowserOpenArgs = parse(arguments, tool)?;
                self.prune_owners(&owner).await;
                let count: usize = self
                    .sessions
                    .lock()
                    .expect("the broker session map")
                    .values()
                    .map(Vec::len)
                    .sum();
                if count >= MAX_BROKER_CONTEXTS {
                    return Err(ToolError::Refused(format!(
                        "{tool}: at most {MAX_BROKER_CONTEXTS} browser sessions may be open"
                    )));
                }
                let opened = self
                    .request(
                        reqwest::Method::POST,
                        "/session/open",
                        Some(json!({})),
                        true,
                    )
                    .await
                    .map_err(|error| refused(tool, error))?;
                let target = opened
                    .get("session")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ToolError::Internal(format!("{tool}: broker omitted session"))
                    })?;
                let capability = opened
                    .get("capability")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ToolError::Internal(format!("{tool}: broker omitted capability"))
                    })?;
                self.remember(&owner, target, &arguments.url, "");
                self.capabilities
                    .lock()
                    .expect("the broker capability map")
                    .insert(target.to_owned(), capability.to_owned());
                Ok(json!({ "target": target, "url": arguments.url }).to_string())
            }
            "browser.navigate" => {
                let arguments: BrowserNavigateArgs = parse(arguments, tool)?;
                if !self.knows(&arguments.target) {
                    return Err(invalid_target());
                }
                let result = self
                    .request(
                        reqwest::Method::POST,
                        &format!("/session/{}/navigate", arguments.target),
                        Some(json!({ "url": arguments.url })),
                        true,
                    )
                    .await
                    .map_err(|error| refused(tool, error))?;
                let title = result
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                if let Some(entry) = self
                    .targets
                    .lock()
                    .expect("the broker target map")
                    .get_mut(&arguments.target)
                {
                    entry.url = arguments.url.clone();
                    entry.title = title;
                }
                Ok(json!({ "navigated": true, "url": arguments.url }).to_string())
            }
            "browser.eval" => {
                let arguments: BrowserEvalArgs = parse(arguments, tool)?;
                if !self.knows(&arguments.target) {
                    return Err(invalid_target());
                }
                let result = self
                    .request(
                        reqwest::Method::POST,
                        &format!("/session/{}/eval", arguments.target),
                        Some(json!({ "expr": arguments.expression })),
                        true,
                    )
                    .await
                    .map_err(|error| refused(tool, error))?;
                let mut value = json!({ "type": result.get("kind").and_then(Value::as_str).unwrap_or("undefined") });
                // A present `value` is forwarded unchanged, including JSON null: the legacy path
                // inserts `"value": null` for `Some(Null)`, and `on` must answer the same shape.
                if let Some(result) = result.get("value") {
                    value["value"] = result.clone();
                }
                Ok(value.to_string())
            }
            "browser.screenshot" => {
                let arguments: BrowserTargetArgs = parse(arguments, tool)?;
                if !self.knows(&arguments.target) {
                    return Err(invalid_target());
                }
                let result = self
                    .request(
                        reqwest::Method::POST,
                        &format!("/session/{}/screenshot", arguments.target),
                        Some(json!({})),
                        true,
                    )
                    .await
                    .map_err(|error| refused(tool, error))?;
                let data = result
                    .get("png_b64")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ToolError::Internal(format!("{tool}: broker omitted png_b64"))
                    })?;
                Ok(json!({
                    "format": "png",
                    "data": data,
                    "bytes": decoded_base64_len(data),
                })
                .to_string())
            }
            "browser.close" => {
                let arguments: BrowserTargetArgs = parse(arguments, tool)?;
                if !self.knows(&arguments.target) {
                    return Err(invalid_target());
                }
                let result = self
                    .request(
                        reqwest::Method::POST,
                        &format!("/session/{}/close", arguments.target),
                        Some(json!({})),
                        false,
                    )
                    .await
                    .map_err(|error| refused(tool, error))?;
                self.targets
                    .lock()
                    .expect("the broker target map")
                    .remove(&arguments.target);
                self.capabilities
                    .lock()
                    .expect("the broker capability map")
                    .remove(&arguments.target);
                for targets in self
                    .sessions
                    .lock()
                    .expect("the broker session map")
                    .values_mut()
                {
                    targets.retain(|target| target != &arguments.target);
                }
                let closed = result
                    .get("closed")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                Ok(json!({ "closed": closed }).to_string())
            }
            "browser.shutdown" => {
                // The shutdown verb ends every MCP session this device knows, including the one
                // that called it; closing them first is the explicit "session ended" mapping.
                self.close_session(&owner).await;
                self.shutdown().await;
                Ok(json!({ "stopped": true }).to_string())
            }
            other => Err(ToolError::Internal(format!(
                "{other}: the browser capability does not declare this tool"
            ))),
        }
    }
}

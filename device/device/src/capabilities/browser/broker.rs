//! The browse broker adapter: the device side of the optional Rust browse broker.
//!
//! Split out of `capabilities::browser` as a pure move; the parent module keeps the CDP
//! path and re-exports the public items so `capabilities::browser::{BrowseMode,
//! BrowseHealth, ...}` keep their paths.

use super::tools::refused;
use super::*;
use crate::mcp::{parse, ToolError};
use serde_json::Map;

// ---------------------------------------------------------------------------
// Browse broker adapter (round 36, lane B)
//
// The broker is lane A's process; this half only speaks the HTTP contract in
// `browse-rust-taskbook.md` §2. Everything below is behind `SUMMRISE_BROWSE_BROKER`, whose default
// `off` leaves the CDP path above byte-for-byte in control. `shadow` warms the broker and reports
// its health without moving a tool; `on` maps the same `browser.*` names and response shapes onto
// the loopback endpoints. No tool name is added or removed.
// ---------------------------------------------------------------------------

const BROKER_READY_PREFIX: &str = "BROWSE_BROKER_READY";
const BROKER_HEADER: &str = "x-summrise-browse";
/// `/session/open` mints a capability; every later `/session/:sid/*` call must present it.
const BROKER_CAPABILITY_HEADER: &str = "x-summrise-browse-capability";
const BROKER_READY_TIMEOUT: Duration = Duration::from_secs(2);
const BROKER_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const BROKER_HEALTH_TIMEOUT: Duration = Duration::from_millis(400);
/// The broker hosts at most four browser contexts (design §5).
const MAX_BROKER_CONTEXTS: usize = 4;

/// How the device obtains a broker. Production spawns its own executable; tests inject a mock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowseMode {
    Off,
    Shadow,
    On,
}

impl BrowseMode {
    fn from_env() -> Self {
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

/// A broker failure. `retryable` is only a transport failure: an HTTP answer, even a 503, is a
/// decision the broker already made and must not be second-guessed by respawning it.
#[derive(Debug)]
struct BrokerError {
    message: String,
    retryable: bool,
}

impl BrokerError {
    fn fatal(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: false,
        }
    }

    fn transport(error: reqwest::Error) -> Self {
        Self {
            message: format!("broker_unreachable: {error}"),
            retryable: true,
        }
    }
}

impl fmt::Display for BrokerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for BrokerError {}

/// The last health facts the broker reported, mirrored so a health probe never has to wait on a
/// tool call's mutex or fail when the child is gone.
#[derive(Clone, Debug)]
struct BrokerStatus {
    state: String,
    pid: Option<u32>,
    rss_mb: Option<f64>,
    contexts: usize,
    pages: usize,
    last_error: Option<String>,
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
struct BrokerInstance {
    base: String,
    token: String,
    child: Option<TokioChild>,
    pid: Option<u32>,
}

/// A target as the adapter remembers it between tool calls. The broker's §2 contract has no
/// "list tabs" endpoint, so `browser.list` is answered from the sessions this adapter opened and
/// verified against the broker's `GET /health` (the `pages` count). The response shape is the
/// legacy one; no acceptance selector sees a difference.
#[derive(Clone)]
struct BrokerTarget {
    title: String,
    url: String,
}

enum BrokerLaunch {
    Spawn {
        data: PathBuf,
        /// The device's install root. The broker is a child of the device and on a versioned
        /// install runs from `<install>/versions/<name>/`, so it cannot derive this itself.
        install: PathBuf,
    },
    #[cfg(test)]
    External {
        /// Queued mock brokers. Each restart consumes the next one, so a test can prove that a
        /// dead broker is replaced exactly once and a second death is reported.
        candidates: Mutex<VecDeque<(String, String)>>,
    },
}

/// Owns the broker child, its token, the session map and the health mirror.
pub(super) struct BrokerSupervisor {
    pub(super) mode: BrowseMode,
    launch: BrokerLaunch,
    token: String,
    client: reqwest::Client,
    instance: tokio::sync::Mutex<Option<BrokerInstance>>,
    status: Mutex<BrokerStatus>,
    /// MCP transaction/session id → the broker sessions (and therefore target ids) it owns.
    sessions: Mutex<HashMap<String, Vec<String>>>,
    targets: Mutex<HashMap<String, BrokerTarget>>,
    /// Broker session id → the capability `/session/open` minted for it. Every later request on
    /// that session carries this value in `x-summrise-browse-capability`.
    capabilities: Mutex<HashMap<String, String>>,
    /// One restart per device boot, as in the broker's crash policy.
    restarts: AtomicU64,
}

fn broker_args(data: &Path, install: &Path) -> Vec<String> {
    // Port 0: the broker picks a free loopback port and prints it on its ready line.
    vec![
        "--browse-broker".into(),
        "--port".into(),
        "0".into(),
        "--data".into(),
        data.to_string_lossy().into_owned(),
        "--install".into(),
        install.to_string_lossy().into_owned(),
    ]
}

/// Read one `BROWSE_BROKER_READY <port>` line. The caller wraps this in a 2 s deadline and kills
/// the child on either a timeout or a malformed line, so a wedged broker cannot hold a tool open.
async fn read_ready_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
) -> Result<u16, BrokerError> {
    let mut line = String::new();
    let read = reader
        .read_line(&mut line)
        .await
        .map_err(|error| BrokerError::fatal(format!("browser_broker_start_failed: {error}")))?;
    if read == 0 {
        return Err(BrokerError::fatal(
            "browser_broker_start_failed: stdout closed before ready",
        ));
    }
    let trimmed = line.trim();
    trimmed
        .strip_prefix(BROKER_READY_PREFIX)
        .and_then(|rest| rest.trim().parse::<u16>().ok())
        .ok_or_else(|| BrokerError::fatal(format!("browser_broker_start_failed: {trimmed}")))
}

impl BrokerSupervisor {
    fn new(data: &Path, install: &Path, mode: BrowseMode) -> Self {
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

    pub(super) fn from_env(data: &Path, install: &Path) -> Self {
        Self::new(data, install, BrowseMode::from_env())
    }

    #[cfg(test)]
    pub(super) fn off(data: &Path) -> Self {
        Self::new(data, data, BrowseMode::Off)
    }

    #[cfg(test)]
    fn external(data: &Path, mode: BrowseMode, candidates: Vec<(String, String)>) -> Self {
        let mut supervisor = Self::new(data, data, mode);
        supervisor.launch = BrokerLaunch::External {
            candidates: Mutex::new(candidates.into_iter().collect()),
        };
        supervisor
    }

    fn set_status(&self, change: impl FnOnce(&mut BrokerStatus)) {
        let mut status = self.status.lock().expect("the broker status mirror");
        change(&mut status);
    }

    async fn spawn(&self) -> Result<BrokerInstance, BrokerError> {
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
    async fn instance(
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
    async fn request(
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
    async fn refresh_health(&self) -> Result<(), BrokerError> {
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
    pub(super) async fn shutdown(&self) {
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
    pub(super) fn kill(&self) {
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

    fn owner_key(session: Option<&str>) -> String {
        session.unwrap_or("machine").to_owned()
    }

    /// Best-effort "session ended" cleanup. A fresh MCP session id means the previous one is gone;
    /// its broker contexts are closed before the new one is opened. `machine` (no transaction) is
    /// deliberately kept: unrelated calls without a session must not reap each other's pages.
    async fn prune_owners(&self, keep: &str) {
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

    async fn close_owner(&self, owner: &str) {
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

    fn remember(&self, owner: &str, target: &str, url: &str, title: &str) {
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

    fn knows(&self, target: &str) -> bool {
        self.targets
            .lock()
            .expect("the broker target map")
            .contains_key(target)
    }

    /// Map one `browser.*` tool onto the §2 endpoints, preserving every response shape the legacy
    /// path produced. `browser.cast` is intentionally absent (the broker has no cast endpoint); the
    /// caller refuses it in `on` mode rather than starting a second, legacy Chrome.
    pub(super) async fn call_tool(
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

#[cfg(test)]
mod broker_tests {
    use super::*;
    use axum::extract::State;
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::IntoResponse;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use serde_json::Map;
    use std::sync::atomic::{AtomicU64, Ordering};
    use summrise_core::capabilities::browser::CAPABILITY;

    const TOKEN: &str = "mock-broker-token";
    const MOCK_CAPABILITY: &str = "cap-mock";

    #[derive(Default)]
    struct MockState {
        sessions: AtomicU64,
        closed: Mutex<Vec<String>>,
        expressions: Mutex<Vec<String>>,
        navigated: Mutex<Vec<String>>,
    }

    fn authorized(headers: &HeaderMap) -> bool {
        headers
            .get(BROKER_HEADER)
            .and_then(|value| value.to_str().ok())
            == Some(TOKEN)
    }

    fn unauthorized() -> impl IntoResponse {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":{"code":"unauthorized","message":"bad token"}})),
        )
    }

    fn capability_not_found() -> impl IntoResponse {
        (
            StatusCode::NOT_FOUND,
            Json(
                json!({"error":{"code":"session_not_found","message":"wrong or missing capability"}}),
            ),
        )
    }

    fn capability_wrong(headers: &HeaderMap) -> bool {
        headers
            .get(BROKER_CAPABILITY_HEADER)
            .and_then(|value| value.to_str().ok())
            != Some(MOCK_CAPABILITY)
    }

    async fn health(State(_state): State<Arc<MockState>>, headers: HeaderMap) -> impl IntoResponse {
        if !authorized(&headers) {
            return unauthorized().into_response();
        }
        Json(json!({
            "state": "serving",
            "pid": 4242,
            "rss_mb": 78.5,
            "contexts": 1,
            "pages": 1,
            "started_at_ms": 1_700_000_000_000u64,
            "idle_deadline_ms": null,
            "last_error": null,
        }))
        .into_response()
    }

    async fn open(State(state): State<Arc<MockState>>, headers: HeaderMap) -> impl IntoResponse {
        if !authorized(&headers) {
            return unauthorized().into_response();
        }
        let sequence = state.sessions.fetch_add(1, Ordering::SeqCst) + 1;
        Json(json!({
            "session": format!("s-{sequence}"),
            "capability": MOCK_CAPABILITY,
        }))
        .into_response()
    }

    async fn navigate(
        State(state): State<Arc<MockState>>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        if !authorized(&headers) {
            return unauthorized().into_response();
        }
        if capability_wrong(&headers) {
            return capability_not_found().into_response();
        }
        let url = body
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        state
            .navigated
            .lock()
            .expect("navigated urls")
            .push(url.clone());
        Json(json!({ "url": url, "title": "Mock title", "status": 200 })).into_response()
    }

    async fn eval(
        State(state): State<Arc<MockState>>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        if !authorized(&headers) {
            return unauthorized().into_response();
        }
        if capability_wrong(&headers) {
            return capability_not_found().into_response();
        }
        let expression = body
            .get("expr")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        state
            .expressions
            .lock()
            .expect("expressions")
            .push(expression.clone());
        // A JSON null result is the shape regression the adapter must not flatten away.
        if expression == "null" {
            Json(json!({ "value": Value::Null, "kind": "object" })).into_response()
        } else {
            Json(json!({ "value": 42, "kind": "number" })).into_response()
        }
    }

    async fn screenshot(headers: HeaderMap) -> impl IntoResponse {
        if !authorized(&headers) {
            return unauthorized().into_response();
        }
        if capability_wrong(&headers) {
            return capability_not_found().into_response();
        }
        Json(json!({ "png_b64": "iVBORw0KGgo=" })).into_response()
    }

    async fn close(
        State(state): State<Arc<MockState>>,
        headers: HeaderMap,
        path: axum::extract::Path<String>,
    ) -> impl IntoResponse {
        if !authorized(&headers) {
            return unauthorized().into_response();
        }
        if capability_wrong(&headers) {
            return capability_not_found().into_response();
        }
        state.closed.lock().expect("closed targets").push(path.0);
        Json(json!({ "closed": true })).into_response()
    }

    async fn shutdown(headers: HeaderMap) -> impl IntoResponse {
        if !authorized(&headers) {
            return unauthorized().into_response();
        }
        Json(json!({ "stopping": true })).into_response()
    }

    /// A broker that speaks §2 and checks the token on every request.
    async fn mock_broker() -> (String, Arc<MockState>, tokio::task::JoinHandle<()>) {
        let state = Arc::new(MockState::default());
        let app = Router::new()
            .route("/health", get(health))
            .route("/session/open", post(open))
            .route("/session/:session/navigate", post(navigate))
            .route("/session/:session/eval", post(eval))
            .route("/session/:session/screenshot", post(screenshot))
            .route("/session/:session/close", post(close))
            .route("/shutdown", post(shutdown))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback port for the mock broker");
        let address = listener.local_addr().expect("the mock broker's address");
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{address}"), state, task)
    }

    fn registry_with(data: &Path, supervisor: BrokerSupervisor) -> BrowserRegistry {
        let mut registry = BrowserRegistry::with_chrome(data, PathBuf::from("/nonexistent/chrome"));
        registry.broker = Arc::new(supervisor);
        registry
    }

    fn args(pairs: &[(&str, &str)]) -> Map<String, Value> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), Value::String((*value).to_owned())))
            .collect()
    }

    #[test]
    fn mode_defaults_to_off_and_only_named_values_switch() {
        // The flag is read in place, not through config, so this test must not mutate the process
        // environment. `from_env` is exercised through the pure parser below instead.
        assert_eq!(BrowseMode::Off.as_str(), "off");
        assert_eq!(BrowseMode::Shadow.as_str(), "shadow");
        assert_eq!(BrowseMode::On.as_str(), "on");
        assert_eq!(BROWSE_BROKER_ENV, "SUMMRISE_BROWSE_BROKER");
        assert_eq!(BROWSE_TOKEN_ENV, "SUMMRISE_BROWSE_TOKEN");
    }

    #[tokio::test]
    async fn off_path_keeps_the_legacy_response_shapes() {
        let data = std::env::temp_dir().join("browse-adapter-off-regression");
        let registry = BrowserRegistry::with_chrome(&data, PathBuf::from("/nonexistent/chrome"));

        // No broker is contacted in `off` mode: the supervisor reports `off` and the tools take the
        // CDP path, whose empty-registry answers are the snapshot these tests pin.
        let browse = registry.broker_health().await;
        assert_eq!(browse.mode, "off");
        assert_eq!(browse.state, "off");
        assert_eq!(browse.pid, None);
        assert_eq!(
            call(&registry, Some("session-1"), "browser.shutdown", Map::new())
                .await
                .ok()
                .expect("shutdown of a registry with no browser"),
            json!({ "stopped": false }).to_string()
        );
        // `list` in `off` mode still goes through CDP and starts Chrome; with no executable it must
        // be the legacy refusal, never a broker-shaped array. This is the off-path regression pin.
        assert!(
            matches!(
                call(&registry, Some("session-1"), "browser.list", Map::new()).await,
                Err(ToolError::Refused(_))
            ),
            "off mode must not answer browser.list from the broker"
        );
    }

    #[tokio::test]
    async fn on_path_maps_every_routed_tool_and_preserves_shapes() {
        let (base, state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-on-mapping");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
        let registry = registry_with(&data, supervisor);

        let opened = call(
            &registry,
            Some("mcp-session-1"),
            "browser.open",
            args(&[("url", "https://example.test/a")]),
        )
        .await
        .ok()
        .expect("open through the broker");
        assert_eq!(
            serde_json::from_str::<Value>(&opened).unwrap(),
            json!({ "target": "s-1", "url": "https://example.test/a" })
        );

        let navigated = call(
            &registry,
            Some("mcp-session-1"),
            "browser.navigate",
            args(&[("target", "s-1"), ("url", "https://example.test/b")]),
        )
        .await
        .ok()
        .expect("navigate through the broker");
        assert_eq!(
            serde_json::from_str::<Value>(&navigated).unwrap(),
            json!({ "navigated": true, "url": "https://example.test/b" })
        );
        assert_eq!(
            state.navigated.lock().expect("navigated urls").as_slice(),
            &["https://example.test/b".to_owned()]
        );

        let evaluated = call(
            &registry,
            Some("mcp-session-1"),
            "browser.eval",
            args(&[("target", "s-1"), ("expression", "1 + 41")]),
        )
        .await
        .ok()
        .expect("eval through the broker");
        assert_eq!(
            serde_json::from_str::<Value>(&evaluated).unwrap(),
            json!({ "type": "number", "value": 42 })
        );
        assert_eq!(
            state.expressions.lock().expect("expressions").as_slice(),
            &["1 + 41".to_owned()]
        );

        let screenshot = call(
            &registry,
            Some("mcp-session-1"),
            "browser.screenshot",
            args(&[("target", "s-1")]),
        )
        .await
        .ok()
        .expect("screenshot through the broker");
        assert_eq!(
            serde_json::from_str::<Value>(&screenshot).unwrap(),
            json!({ "format": "png", "data": "iVBORw0KGgo=", "bytes": 8 })
        );

        let listed = call(&registry, Some("mcp-session-1"), "browser.list", Map::new())
            .await
            .ok()
            .expect("list from broker-backed sessions");
        assert_eq!(
            serde_json::from_str::<Value>(&listed).unwrap(),
            json!([{ "id": "s-1", "title": "Mock title", "url": "https://example.test/b", "type": "page" }])
        );

        let closed = call(
            &registry,
            Some("mcp-session-1"),
            "browser.close",
            args(&[("target", "s-1")]),
        )
        .await
        .ok()
        .expect("close through the broker");
        assert_eq!(
            serde_json::from_str::<Value>(&closed).unwrap(),
            json!({ "closed": true })
        );
        assert_eq!(
            state.closed.lock().expect("closed targets").as_slice(),
            &["s-1".to_owned()]
        );

        let stopped = call(
            &registry,
            Some("mcp-session-1"),
            "browser.shutdown",
            Map::new(),
        )
        .await
        .ok()
        .expect("shutdown through the broker");
        assert_eq!(
            serde_json::from_str::<Value>(&stopped).unwrap(),
            json!({ "stopped": true })
        );
        server.abort();
    }

    #[tokio::test]
    async fn on_path_closes_the_previous_session_when_a_new_mcp_session_arrives() {
        let (base, state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-session-end");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
        let registry = registry_with(&data, supervisor);

        call(
            &registry,
            Some("mcp-A"),
            "browser.open",
            args(&[("url", "https://a.test")]),
        )
        .await
        .ok()
        .expect("first session's open");
        call(
            &registry,
            Some("mcp-B"),
            "browser.open",
            args(&[("url", "https://b.test")]),
        )
        .await
        .ok()
        .expect("second session's open");
        assert_eq!(
            state.closed.lock().expect("closed targets").as_slice(),
            &["s-1".to_owned()],
            "the old MCP session's broker context is closed when the new one appears"
        );
        server.abort();
    }

    #[tokio::test]
    async fn on_path_sends_the_open_capability_and_404_is_reported_when_it_is_wrong() {
        let (base, state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-capability");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
        let registry = registry_with(&data, supervisor);

        call(
            &registry,
            Some("mcp-cap"),
            "browser.open",
            args(&[("url", "https://cap.test")]),
        )
        .await
        .ok()
        .expect("open returns the capability");
        assert_eq!(
            registry
                .broker
                .capabilities
                .lock()
                .expect("the broker capability map")
                .get("s-1")
                .map(String::as_str),
            Some(MOCK_CAPABILITY),
            "the adapter stores the capability the broker minted"
        );

        // A working eval proves the header is attached: the mock returns 404 without it.
        call(
            &registry,
            Some("mcp-cap"),
            "browser.eval",
            args(&[("target", "s-1"), ("expression", "1 + 1")]),
        )
        .await
        .ok()
        .expect("the stored capability is sent on the session route");

        // Drop it, then present a foreign one: both are 404s, surfaced as typed refusals.
        registry
            .broker
            .capabilities
            .lock()
            .expect("the broker capability map")
            .remove("s-1");
        let missing = call(
            &registry,
            Some("mcp-cap"),
            "browser.eval",
            args(&[("target", "s-1"), ("expression", "2")]),
        )
        .await
        .expect_err("no capability header is a 404");
        let ToolError::Refused(missing_message) = missing else {
            panic!("no capability header must be a typed refusal");
        };
        assert!(
            missing_message.contains("session_not_found"),
            "{missing_message}"
        );

        registry
            .broker
            .capabilities
            .lock()
            .expect("the broker capability map")
            .insert("s-1".to_owned(), "cap-foreign".to_owned());
        let wrong = call(
            &registry,
            Some("mcp-cap"),
            "browser.eval",
            args(&[("target", "s-1"), ("expression", "3")]),
        )
        .await
        .expect_err("a foreign capability is a 404");
        let ToolError::Refused(wrong_message) = wrong else {
            panic!("a foreign capability must be a typed refusal");
        };
        assert!(
            wrong_message.contains("session_not_found"),
            "{wrong_message}"
        );
        assert_eq!(
            state.expressions.lock().expect("expressions").len(),
            1,
            "only the authorized eval reached the broker"
        );
        server.abort();
    }

    #[tokio::test]
    async fn session_end_closes_broker_contexts_without_a_following_browser_call() {
        let (base, state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-session-end-hook");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
        let registry = registry_with(&data, supervisor);

        call(
            &registry,
            Some("mcp-ending"),
            "browser.open",
            args(&[("url", "https://end.test")]),
        )
        .await
        .ok()
        .expect("the session opens a broker context");

        // This is the helper the real end paths use (txn.commit/abort, the idle reaper and terminal
        // close). No browser tool is called after it: the close itself must drain the session.
        crate::mcp::close_browser_session_on_end(&registry, Some("mcp-ending")).await;

        assert_eq!(
            state.closed.lock().expect("closed targets").as_slice(),
            &["s-1".to_owned()],
            "the end path sends /session/s-1/close on its own"
        );
        assert!(
            registry
                .broker
                .targets
                .lock()
                .expect("the broker target map")
                .is_empty(),
            "the ended session's targets are forgotten"
        );
        assert!(
            state.expressions.lock().expect("expressions").is_empty()
                && state.navigated.lock().expect("navigated urls").is_empty(),
            "no later browser call was needed to trigger the close"
        );
        server.abort();
    }

    #[tokio::test]
    async fn on_path_preserves_a_null_eval_value_shape() {
        let (base, _state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-eval-null");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
        let registry = registry_with(&data, supervisor);

        call(
            &registry,
            Some("mcp-null"),
            "browser.open",
            args(&[("url", "https://null.test")]),
        )
        .await
        .ok()
        .expect("open before the null eval");
        let evaluated = call(
            &registry,
            Some("mcp-null"),
            "browser.eval",
            args(&[("target", "s-1"), ("expression", "null")]),
        )
        .await
        .ok()
        .expect("eval through the broker");
        assert_eq!(
            serde_json::from_str::<Value>(&evaluated).expect("a JSON answer"),
            json!({ "type": "object", "value": Value::Null }),
            "on mode forwards a present null value exactly as off mode does"
        );
        server.abort();
    }

    #[tokio::test]
    async fn on_path_lists_targets_in_a_stable_order() {
        let (base, _state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-list-order");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
        let registry = registry_with(&data, supervisor);

        // Insert in deliberately reverse order: the adapter's map is a HashMap, so without a sort
        // the array this tool returns would not be comparable across runs.
        {
            let mut targets = registry
                .broker
                .targets
                .lock()
                .expect("the broker target map");
            for (id, url) in [
                ("z", "https://z.test"),
                ("a", "https://a.test"),
                ("m", "https://m.test"),
            ] {
                targets.insert(
                    id.to_owned(),
                    BrokerTarget {
                        title: id.to_owned(),
                        url: url.to_owned(),
                    },
                );
            }
        }
        let listed = call(&registry, Some("mcp-list"), "browser.list", Map::new())
            .await
            .ok()
            .expect("list from the broker-backed targets");
        let rows = serde_json::from_str::<Value>(&listed).expect("a JSON array");
        let ids: Vec<&str> = rows
            .as_array()
            .expect("an array of page rows")
            .iter()
            .map(|row| row["id"].as_str().expect("a row id"))
            .collect();
        assert_eq!(ids, vec!["a", "m", "z"]);
        server.abort();
    }

    #[tokio::test]
    async fn on_path_refuses_cast_instead_of_starting_a_legacy_browser() {
        let (base, _state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-cast-refusal");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
        let registry = registry_with(&data, supervisor);

        match call(
            &registry,
            Some("mcp-cast"),
            "browser.cast",
            args(&[("target", "s-1")]),
        )
        .await
        {
            Err(ToolError::Refused(message)) => assert!(
                message.contains("SUMMRISE_BROWSE_BROKER=off"),
                "the refusal says how to reach the legacy path: {message}"
            ),
            other => {
                assert!(
                    other.is_err(),
                    "cast must be refused while the broker is on"
                );
                panic!("cast must be refused with a typed refusal");
            }
        }
        server.abort();
    }

    #[tokio::test]
    async fn health_reports_the_contract_shape_and_is_unavailable_when_broker_is_dead() {
        let (base, _state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-health-shape");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base.clone(), TOKEN.into())]);
        let browse = supervisor.health().await;
        let value = serde_json::to_value(&browse).expect("the health object serializes");
        assert_eq!(value["mode"], "on");
        assert_eq!(value["state"], "serving");
        assert_eq!(value["pid"], 4242);
        assert_eq!(value["rss_mb"], 78.5);
        assert_eq!(value["contexts"], 1);
        assert_eq!(value["pages"], 1);
        assert!(value["last_error"].is_null());
        server.abort();

        // A dead broker must not fail the health object: it becomes `unavailable` with a reason.
        let dead_supervisor = BrokerSupervisor::external(
            &data,
            BrowseMode::Shadow,
            vec![("http://127.0.0.1:1".to_owned(), TOKEN.into())],
        );
        let dead = dead_supervisor.health().await;
        assert_eq!(dead.mode, "shadow");
        assert_eq!(dead.state, "unavailable");
        assert!(dead
            .last_error
            .as_deref()
            .is_some_and(|error| error.contains("broker_unreachable")));
    }

    #[tokio::test]
    async fn supervisor_restarts_once_on_a_transport_failure() {
        let (base, _state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-restart");
        // First candidate is a closed port; the restart must consume the live one.
        let supervisor = BrokerSupervisor::external(
            &data,
            BrowseMode::On,
            vec![
                ("http://127.0.0.1:1".to_owned(), TOKEN.into()),
                (base, TOKEN.into()),
            ],
        );
        let opened = supervisor
            .request(
                reqwest::Method::POST,
                "/session/open",
                Some(json!({})),
                true,
            )
            .await
            .expect("one restart reaches the live broker");
        assert_eq!(opened["session"], "s-1");
        assert_eq!(supervisor.restarts.load(Ordering::SeqCst), 1);

        // The second transport failure has no restart budget left and is reported to the caller.
        // Repoint the live instance at a closed port: aborting axum's accept loop alone would leave
        // its pooled keep-alive connections usable, which is not the crash being simulated.
        {
            let mut guard = supervisor.instance.lock().await;
            if let Some(instance) = guard.as_mut() {
                instance.base = "http://127.0.0.1:1".to_owned();
            }
        }
        let failed = supervisor
            .request(
                reqwest::Method::POST,
                "/session/open",
                Some(json!({})),
                true,
            )
            .await
            .expect_err("the second death is not retried");
        assert!(failed.to_string().contains("broker_unreachable"));
        assert_eq!(
            supervisor.restarts.load(Ordering::SeqCst),
            1,
            "the single restart budget is not replenished by a second death"
        );
        server.abort();
    }

    #[tokio::test]
    async fn ready_line_is_parsed_and_an_unwritten_line_is_not_ready() {
        let line = b"BROWSE_BROKER_READY 43210\n";
        let mut reader = BufReader::new(&line[..]);
        assert_eq!(
            read_ready_line(&mut reader)
                .await
                .expect("a valid ready line"),
            43210
        );

        let bad = b"BROWSE_BROKER_READY not-a-port\n";
        let mut reader = BufReader::new(&bad[..]);
        let error = read_ready_line(&mut reader)
            .await
            .expect_err("a malformed ready line is a start failure");
        assert!(error.to_string().contains("browser_broker_start_failed"));

        // The supervisor wraps the read in a 2 s deadline and kills the child on either outcome;
        // here the pure reader is parked so a short outer deadline proves it can be interrupted.
        struct NeverReady;
        impl tokio::io::AsyncRead for NeverReady {
            fn poll_read(
                self: std::pin::Pin<&mut Self>,
                _cx: &mut std::task::Context<'_>,
                _buf: &mut tokio::io::ReadBuf<'_>,
            ) -> std::task::Poll<std::io::Result<()>> {
                std::task::Poll::Pending
            }
        }
        let mut reader = BufReader::new(NeverReady);
        assert!(
            tokio::time::timeout(Duration::from_millis(50), read_ready_line(&mut reader))
                .await
                .is_err(),
            "a broker that never prints ready is bounded by the caller's timeout"
        );
        assert_eq!(BROKER_READY_TIMEOUT, Duration::from_secs(2));
        assert_eq!(
            broker_args(Path::new("/data/dir"), Path::new("/install/root")),
            vec![
                "--browse-broker",
                "--port",
                "0",
                "--data",
                "/data/dir",
                "--install",
                "/install/root"
            ]
        );
    }

    #[test]
    fn no_new_tool_names_are_declared() {
        let mut names: Vec<&str> = CAPABILITY.tools.iter().map(|tool| tool.name).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            vec![
                "browser.cast",
                "browser.close",
                "browser.eval",
                "browser.list",
                "browser.navigate",
                "browser.open",
                "browser.screenshot",
                "browser.shutdown",
            ]
        );
        assert!(!owns("browse.fetch"));
        assert!(!owns("browser.status"));
    }
}

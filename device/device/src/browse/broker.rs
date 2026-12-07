//! The browse broker: one loopback HTTP surface, one browser tree, one state machine.
//!
//! The broker is a hidden `summrise-device` subcommand. The device passes the per-boot token in
//! `SUMMRISE_BROWSE_TOKEN`, reads `BROWSE_BROKER_READY <port>` from stdout, and then speaks the §2
//! JSON contract over 127.0.0.1 only. Chrome is started lazily on the first read/session, owned by
//! one `ChromeProcess`, and drains on idle (60 s), hard lifetime (15 min), or `/shutdown`.

use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::{Path as PathParam, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use rand_core::{OsRng, RngCore};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::{watch, Mutex};
// Tokio's Instant follows `tokio::time::pause()`, so the idle/hard-deadline tests need no
// wall-clock sleeps. `SystemTime` below stays real for the reported epoch milliseconds.
use tokio::time::Instant;

use super::cdp::{AxNode, CdpClient, CdpError};
use super::limits::{
    cap_base64, context_fits, page_fits, push_lru, request_timeout, truncate_str, CHROME_READY_MS,
    CRASH_RETRIES, IDLE_TIMEOUT, MAX_CONTEXTS, MAX_RESPONSE_BYTES, MAX_SCREENSHOT_BYTES,
    MAX_WIRE_BYTES,
};
use super::redact::{register_secret, scrub, scrub_value};

const TOKEN_ENV: &str = "SUMMRISE_BROWSE_TOKEN";
const ALLOW_SYSTEM_ENV: &str = "SUMMRISE_BROWSE_ALLOW_SYSTEM_BROWSER";
const ALLOW_HOSTS_ENV: &str = "SUMMRISE_BROWSE_ALLOW_HOSTS";
const TOKEN_HEADER: &str = "x-summrise-browse";
const CAPABILITY_HEADER: &str = "x-summrise-browse-capability";
const OWNER_HEADER: &str = "x-summrise-browse-owner";
const READY_LINE: &str = "BROWSE_BROKER_READY";

/// The lifecycle in design §4. `recovering` is the one-restart state between a crash and serving.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lifecycle {
    Starting,
    Ready,
    Serving,
    Idle,
    Recovering,
    Draining,
    Stopped,
    Failed,
}

impl Lifecycle {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Ready => "ready",
            Self::Serving => "serving",
            Self::Idle => "idle",
            Self::Recovering => "recovering",
            Self::Draining => "draining",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
        }
    }
}

/// A JSON error body shaped as `{error:{code,message,detail?}}`.
#[derive(Debug)]
struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
    detail: Option<String>,
}

impl ApiError {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: scrub(&message.into()),
            detail: None,
        }
    }

    fn bad(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, code, message)
    }

    fn unauthorized() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "missing or wrong browse token",
        )
    }

    fn not_found(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, code, message)
    }

    fn limit(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, "limit", message)
    }

    fn unavailable(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::SERVICE_UNAVAILABLE, code, message)
    }

    fn timeout(method: &str) -> Self {
        Self::new(
            StatusCode::GATEWAY_TIMEOUT,
            "timeout",
            format!("{method} exceeded its deadline"),
        )
    }

    fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(scrub(&detail.into()));
        self
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut error = json!({
            "code": self.code,
            "message": scrub(&self.message),
        });
        if let Some(detail) = self.detail {
            error
                .as_object_mut()
                .expect("the error object is built as an object")
                .insert("detail".to_owned(), Value::String(scrub(&detail)));
        }
        (self.status, Json(json!({ "error": error }))).into_response()
    }
}

impl From<CdpError> for ApiError {
    fn from(error: CdpError) -> Self {
        match error {
            CdpError::Timeout {
                ref method,
                timeout_ms,
            } => Self::timeout(method).with_detail(format!("{timeout_ms} ms")),
            CdpError::MessageTooLarge { bytes, max } => {
                Self::limit(format!("a CDP message of {bytes} bytes exceeds {max}"))
            }
            CdpError::Protocol { ref message, .. } if message.contains("clipboard_refused") => {
                Self::bad("clipboard_refused", "clipboard access is not available")
            }
            other => Self::unavailable("browser_crashed", other.to_string()),
        }
    }
}

type ApiResult<T> = Result<T, ApiError>;

#[derive(Debug, Deserialize)]
struct ReadRequest {
    url: String,
    wait_until: Option<String>,
    timeout_ms: Option<u64>,
    screenshot: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct NavigateRequest {
    url: String,
    timeout_ms: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct RefRequest {
    #[serde(rename = "ref")]
    reference: String,
}

#[derive(Debug, Deserialize)]
struct TypeRequest {
    #[serde(rename = "ref")]
    reference: String,
    text: String,
    submit: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct EvalRequest {
    expr: String,
}

/// One MCP session's browser context. `pages` is the per-context tab count the ceiling checks.
/// `capability` is the bearer proof returned at open; `owner` is the optional caller identity that
/// the boot token alone cannot spoof.
#[derive(Clone, Debug)]
struct Session {
    id: String,
    context: String,
    target: String,
    connection: String,
    pages: usize,
    capability: String,
    owner: Option<String>,
}

/// What the HTTP layer knows about the caller of a session route.
#[derive(Clone, Debug, Default)]
struct Caller {
    capability: Option<String>,
    owner: Option<String>,
}

impl Caller {
    fn from_headers(headers: &HeaderMap) -> Self {
        Self {
            capability: headers
                .get(CAPABILITY_HEADER)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned),
            owner: headers
                .get(OWNER_HEADER)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned),
        }
    }
}

/// Constant-shape comparison: neither a token nor a capability becomes a prefix oracle.
fn secret_eq(provided: Option<&str>, expected: &str) -> bool {
    let Some(provided) = provided else {
        return false;
    };
    let a = provided.as_bytes();
    let b = expected.as_bytes();
    let mut difference = a.len() ^ b.len();
    for (left, right) in a.iter().zip(b) {
        difference |= (left ^ right) as usize;
    }
    difference == 0
}

/// The browser process and the guard that kills its whole tree on drop.
struct ChromeProcess {
    child: Child,
    guard: crate::winsys::ProcessGuard,
    profile: PathBuf,
}

impl Drop for ChromeProcess {
    fn drop(&mut self) {
        self.guard.terminate(&mut self.child);
        let _ = fs::remove_dir_all(&self.profile);
    }
}

/// Everything the HTTP handlers and the lifecycle supervisor share.
struct Inner {
    lifecycle: Lifecycle,
    started_at_ms: u64,
    hard_deadline: Instant,
    idle_deadline: Option<Instant>,
    chrome: Option<ChromeProcess>,
    cdp: Option<CdpClient>,
    /// A debugger endpoint supplied by a test double, or discovered from DevToolsActivePort.
    endpoint: Option<String>,
    sessions: VecDeque<Session>,
    /// One-off `/read` pages share the same context ceiling as long-lived sessions.
    oneoff: usize,
    inflight: usize,
    last_error: Option<Value>,
    crash_retries: u8,
    data: PathBuf,
    install: PathBuf,
    next_session: u64,
}

impl Inner {
    fn new(data: PathBuf, install: PathBuf) -> Self {
        let now = Instant::now();
        Self {
            lifecycle: Lifecycle::Starting,
            started_at_ms: now_ms(),
            hard_deadline: now + super::limits::HARD_LIFETIME,
            idle_deadline: None,
            chrome: None,
            cdp: None,
            endpoint: None,
            sessions: VecDeque::new(),
            oneoff: 0,
            inflight: 0,
            last_error: None,
            crash_retries: 0,
            data,
            install,
            next_session: 0,
        }
    }

    /// No open context and no in-flight one-off operation: idle can start counting.
    fn idle(&self) -> bool {
        self.sessions.is_empty() && self.oneoff == 0 && self.inflight == 0
    }

    /// Browser contexts in use, including a one-off read that has not yet been disposed.
    fn contexts_in_use(&self) -> usize {
        self.sessions.len() + self.oneoff
    }

    /// Begin one tool call. The first call after startup moves `starting`/`ready` to `serving`.
    fn acquire(&mut self) {
        self.inflight += 1;
        self.idle_deadline = None;
        if matches!(
            self.lifecycle,
            Lifecycle::Starting | Lifecycle::Ready | Lifecycle::Idle
        ) {
            self.lifecycle = Lifecycle::Serving;
        }
    }

    /// End one tool call. The last reference starts the 60 s idle clock.
    fn release(&mut self) {
        self.inflight = self.inflight.saturating_sub(1);
        self.settle_idle();
    }

    /// Called after a session close as well as after a one-off call; both release a reference.
    fn settle_idle(&mut self) {
        if self.idle() && matches!(self.lifecycle, Lifecycle::Serving | Lifecycle::Ready) {
            self.lifecycle = Lifecycle::Idle;
            self.idle_deadline = Some(Instant::now() + IDLE_TIMEOUT);
        }
    }

    fn fail(&mut self, code: &'static str, message: impl Into<String>) {
        self.last_error = Some(scrub_value(&json!({
            "code": code,
            "message": message.into(),
        })));
        self.lifecycle = Lifecycle::Failed;
        self.cdp = None;
        self.chrome = None;
    }

    /// Kill the browser and move to `stopped`. Idempotent, and safe from the supervisor.
    fn begin_drain(&mut self, reason: &str) {
        if matches!(self.lifecycle, Lifecycle::Stopped | Lifecycle::Failed) {
            return;
        }
        self.lifecycle = Lifecycle::Draining;
        self.cdp = None;
        self.chrome = None;
        self.last_error = Some(scrub_value(&json!({ "reason": reason })));
        self.lifecycle = Lifecycle::Stopped;
    }

    fn session(&self, id: &str) -> Option<&Session> {
        self.sessions.iter().find(|session| session.id == id)
    }

    /// The boot token authenticates the socket; a session additionally needs the capability
    /// returned at open. Both a missing capability and a foreign session look like "no such
    /// session", so a caller cannot enumerate ids through different status codes.
    fn authorized_session(&self, id: &str, caller: &Caller) -> Option<&Session> {
        let session = self.session(id)?;
        if !secret_eq(caller.capability.as_deref(), &session.capability) {
            return None;
        }
        if caller.owner.is_some()
            && !secret_eq(
                caller.owner.as_deref(),
                session.owner.as_deref().unwrap_or(""),
            )
        {
            return None;
        }
        Some(session)
    }

    /// Start Chrome on the first real call. A pre-set `endpoint` (test double) skips the spawn.
    async fn ensure_chrome(&mut self) -> ApiResult<()> {
        if self.cdp.is_some() {
            if self.lifecycle == Lifecycle::Starting {
                self.lifecycle = Lifecycle::Ready;
            }
            return Ok(());
        }
        if self.lifecycle == Lifecycle::Failed {
            return Err(ApiError::unavailable(
                "browser_crashed",
                "the browser failed twice in this process",
            ));
        }

        self.lifecycle = Lifecycle::Starting;
        self.last_error = None;
        let endpoint = match self.endpoint.clone() {
            Some(endpoint) => endpoint,
            None => self.spawn_chrome().await?,
        };
        let connect_timeout = Duration::from_millis(CHROME_READY_MS);
        let client = CdpClient::connect(&endpoint, connect_timeout)
            .await
            .map_err(|error| {
                self.fail("browser_crashed", error.to_string());
                ApiError::from(error)
            })?;
        self.cdp = Some(client);
        self.lifecycle = Lifecycle::Ready;
        Ok(())
    }

    async fn spawn_chrome(&mut self) -> ApiResult<String> {
        let install = self.install.clone();
        let executable = resolve_chrome(&install)?;
        let port = free_port()
            .map_err(|error| ApiError::unavailable("browser_launch_failed", error.to_string()))?;
        self.next_session += 1;
        let profile = self.data.join("browse").join(format!(
            "profile-{}-{}",
            std::process::id(),
            self.next_session
        ));
        fs::create_dir_all(&profile)
            .map_err(|error| ApiError::unavailable("browser_launch_failed", error.to_string()))?;
        let log = profile.join("chrome.stderr");
        let args = chrome_args(&executable, port, &profile);
        let (child, guard) = crate::winsys::spawn_limited(&executable, &args, &self.data, &log)
            .map_err(|error| {
                let _ = fs::remove_dir_all(&profile);
                // No unmeasured browser: if the OS memory ceiling cannot be installed, serve a
                // 503 rather than quietly degrading to an unbounded tree.
                if crate::winsys::is_memory_limit_error(&error) {
                    ApiError::unavailable(
                        "browser_memory_limit",
                        "the browser memory limit could not be enforced",
                    )
                } else {
                    ApiError::unavailable("browser_launch_failed", error.to_string())
                }
            })?;
        self.chrome = Some(ChromeProcess {
            child,
            guard,
            profile,
        });
        wait_for_endpoint(port, Duration::from_millis(CHROME_READY_MS)).await
    }
}

#[derive(Clone)]
struct AppState {
    inner: Arc<Mutex<Inner>>,
    token: String,
    stopping: watch::Sender<bool>,
}

/// The parsed `--browse-broker` command line.
#[derive(Debug, PartialEq, Eq)]
struct BrokerArgs {
    port: u16,
    data: PathBuf,
    /// The device's install root. The broker cannot derive it from its own executable: on a
    /// versioned install the device runs from `<install>/versions/<name>/`.
    install: Option<PathBuf>,
}

/// Parse `--browse-broker --port <p> --data <dir> [--install <root>]`. The token is never a
/// command-line argument.
fn parse_args(args: &[OsString]) -> Result<BrokerArgs, String> {
    let mut port = 0u16;
    let mut data: Option<PathBuf> = None;
    let mut install: Option<PathBuf> = None;
    let mut index = 0;
    while index < args.len() {
        let flag = args[index].to_str();
        match flag {
            Some("--port") => {
                index += 1;
                port = args
                    .get(index)
                    .and_then(|value| value.to_str())
                    .and_then(|value| value.parse::<u16>().ok())
                    .ok_or("--port needs a TCP port number (0 picks a free loopback port)")?;
            }
            Some("--data") => {
                index += 1;
                let value = args
                    .get(index)
                    .map(PathBuf::from)
                    .filter(|path| !path.as_os_str().is_empty())
                    .ok_or("--data needs a directory")?;
                data = Some(value);
            }
            Some("--install") => {
                index += 1;
                let value = args
                    .get(index)
                    .map(PathBuf::from)
                    .filter(|path| !path.as_os_str().is_empty())
                    .ok_or("--install needs a directory")?;
                install = Some(value);
            }
            other => return Err(format!("unexpected browse argument: {other:?}")),
        }
        index += 1;
    }
    Ok(BrokerArgs {
        port,
        data: data.ok_or("--data is required")?,
        install,
    })
}

pub async fn from_args(args: &[OsString]) -> Result<(), String> {
    let parsed = parse_args(args)?;
    run(parsed.port, parsed.data, parsed.install).await
}

/// The install root the broker resolves the managed pack under.
///
/// The device passes the root it was started with. Without it, the broker's own executable
/// directory is only correct on a flat install: on a versioned install the executable is
/// `<install>/versions/<name>/summrise-device.exe`, so the version directory is climbed first.
fn install_root(explicit: Option<PathBuf>, exe: Option<&Path>) -> PathBuf {
    explicit
        .or_else(|| {
            exe.and_then(Path::parent)
                .map(crate::updater::install_root_of)
        })
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Bind loopback, announce the bound port, and serve until drained or shut down.
pub async fn run(port: u16, data: PathBuf, install: Option<PathBuf>) -> Result<(), String> {
    let token = std::env::var(TOKEN_ENV)
        .map_err(|_| format!("{TOKEN_ENV} must be set for --browse-broker"))?;
    if token.is_empty() {
        return Err(format!("{TOKEN_ENV} must not be empty"));
    }
    register_secret(&token);
    fs::create_dir_all(&data)
        .map_err(|error| format!("cannot create browse data directory: {error}"))?;
    let install = install_root(install, std::env::current_exe().ok().as_deref());

    let (stopping, stop_rx) = watch::channel(false);
    let state = AppState {
        inner: Arc::new(Mutex::new(Inner::new(data, install))),
        token,
        stopping,
    };
    let app = router(state.clone());

    let listener = TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(|error| format!("cannot bind the browse broker: {error}"))?;
    let bound = listener
        .local_addr()
        .map_err(|error| format!("cannot read the bound address: {error}"))?;
    println!("{READY_LINE} {}", bound.port());
    use std::io::Write as _;
    let _ = std::io::stdout().flush();

    let supervisor = tokio::spawn(supervise(
        state.inner.clone(),
        state.stopping.clone(),
        stop_rx,
    ));
    let mut stop_signal = state.stopping.subscribe();
    let graceful = async move {
        while !*stop_signal.borrow_and_update() {
            if stop_signal.changed().await.is_err() {
                break;
            }
        }
    };
    axum::serve(listener, app)
        .with_graceful_shutdown(graceful)
        .await
        .map_err(|error| format!("the browse broker stopped: {error}"))?;
    supervisor.abort();
    Ok(())
}

fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/read", post(read))
        .route("/session/open", post(session_open))
        .route("/session/:sid/navigate", post(session_navigate))
        .route("/session/:sid/snapshot", post(session_snapshot))
        .route("/session/:sid/click", post(session_click))
        .route("/session/:sid/type", post(session_type))
        .route("/session/:sid/eval", post(session_eval))
        .route("/session/:sid/screenshot", post(session_screenshot))
        .route("/session/:sid/close", post(session_close))
        .route("/shutdown", post(shutdown))
        .layer(middleware::from_fn_with_state(state.clone(), authenticate))
        .with_state(state)
}

/// The per-boot token is the only authority on this socket. A constant-shape comparison keeps the
/// header check from becoming an oracle for the token's prefix.
async fn authenticate(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let matches = secret_eq(
        request
            .headers()
            .get(TOKEN_HEADER)
            .and_then(|value| value.to_str().ok()),
        &state.token,
    );
    if !matches {
        return ApiError::unauthorized().into_response();
    }
    next.run(request).await
}

async fn health(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let inner = state.inner.lock().await;
    Ok(Json(json!({
        "state": inner.lifecycle.as_str(),
        "pid": std::process::id(),
        "rss_mb": rss_mb(),
        "contexts": inner.sessions.len(),
        "pages": inner.sessions.iter().map(|session| session.pages).sum::<usize>(),
        "started_at_ms": inner.started_at_ms,
        "idle_deadline_ms": inner.idle_deadline.map(instant_ms).unwrap_or(0),
        // Health is reachable without a caller identity at the HTTP layer; never echo raw CDP text.
        "last_error": scrub_value(&inner.last_error.clone().unwrap_or(Value::Null)),
    })))
}

async fn read(
    State(state): State<AppState>,
    Json(request): Json<ReadRequest>,
) -> ApiResult<Json<Value>> {
    validate_url(&request.url)?;
    let timeout = request_timeout(request.timeout_ms);
    let mut inner = state.inner.lock().await;
    inner.acquire();
    let result = read_once(&mut inner, &request, timeout).await;
    inner.release();
    result
}

async fn session_open(State(state): State<AppState>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let caller = Caller::from_headers(&headers);
    let mut inner = state.inner.lock().await;
    inner.acquire();
    let result = open_session(&mut inner, caller.owner.as_deref()).await;
    inner.release();
    result
}

async fn session_navigate(
    State(state): State<AppState>,
    PathParam(sid): PathParam<String>,
    headers: HeaderMap,
    Json(request): Json<NavigateRequest>,
) -> ApiResult<Json<Value>> {
    validate_url(&request.url)?;
    let timeout = request_timeout(request.timeout_ms);
    let caller = Caller::from_headers(&headers);
    let mut inner = state.inner.lock().await;
    inner.acquire();
    let result = navigate_session(&mut inner, &sid, &caller, &request.url, timeout).await;
    inner.release();
    result
}

async fn session_snapshot(
    State(state): State<AppState>,
    PathParam(sid): PathParam<String>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let timeout = request_timeout(None);
    let caller = Caller::from_headers(&headers);
    let mut inner = state.inner.lock().await;
    inner.acquire();
    let result = snapshot_session(&mut inner, &sid, &caller, timeout).await;
    inner.release();
    result
}

async fn session_click(
    State(state): State<AppState>,
    PathParam(sid): PathParam<String>,
    headers: HeaderMap,
    Json(request): Json<RefRequest>,
) -> ApiResult<Json<Value>> {
    let timeout = request_timeout(None);
    let caller = Caller::from_headers(&headers);
    let mut inner = state.inner.lock().await;
    inner.acquire();
    let result = click_session(&mut inner, &sid, &caller, &request.reference, timeout).await;
    inner.release();
    result
}

async fn session_type(
    State(state): State<AppState>,
    PathParam(sid): PathParam<String>,
    headers: HeaderMap,
    Json(request): Json<TypeRequest>,
) -> ApiResult<Json<Value>> {
    let timeout = request_timeout(None);
    let caller = Caller::from_headers(&headers);
    let mut inner = state.inner.lock().await;
    inner.acquire();
    let result = type_session(&mut inner, &sid, &caller, &request, timeout).await;
    inner.release();
    result
}

async fn session_eval(
    State(state): State<AppState>,
    PathParam(sid): PathParam<String>,
    headers: HeaderMap,
    Json(request): Json<EvalRequest>,
) -> ApiResult<Json<Value>> {
    let timeout = request_timeout(None);
    let caller = Caller::from_headers(&headers);
    let mut inner = state.inner.lock().await;
    inner.acquire();
    let result = eval_session(&mut inner, &sid, &caller, &request.expr, timeout).await;
    inner.release();
    result
}

async fn session_screenshot(
    State(state): State<AppState>,
    PathParam(sid): PathParam<String>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let timeout = request_timeout(None);
    let caller = Caller::from_headers(&headers);
    let mut inner = state.inner.lock().await;
    inner.acquire();
    let result = screenshot_session(&mut inner, &sid, &caller, timeout).await;
    inner.release();
    result
}

async fn session_close(
    State(state): State<AppState>,
    PathParam(sid): PathParam<String>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let caller = Caller::from_headers(&headers);
    let mut inner = state.inner.lock().await;
    let position = inner
        .sessions
        .iter()
        .position(|session| {
            session.id == sid
                && secret_eq(caller.capability.as_deref(), &session.capability)
                && (caller.owner.is_none()
                    || secret_eq(
                        caller.owner.as_deref(),
                        session.owner.as_deref().unwrap_or(""),
                    ))
        })
        .ok_or_else(|| ApiError::not_found("session_not_found", "no such session"))?;
    let session = inner
        .sessions
        .remove(position)
        .expect("the index was just found");
    if let Some(cdp) = inner.cdp.as_mut() {
        let _ = cdp
            .close_target(&session.target, Duration::from_secs(2))
            .await;
        let _ = cdp
            .dispose_context(&session.context, Duration::from_secs(2))
            .await;
    }
    inner.settle_idle();
    Ok(Json(json!({ "closed": true })))
}

async fn shutdown(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let _ = state.stopping.send(true);
    Ok(Json(json!({ "stopping": true })))
}

/// A navigation that becomes a download is a refusal. `Page.setDownloadBehavior(deny)` already
/// stops the file from being written; this rejects the tool call as well.
fn refuse_download(cdp: &CdpClient) -> ApiResult<()> {
    if cdp.download_seen() {
        Err(ApiError::bad(
            "download_refused",
            "the navigation turned into a download",
        ))
    } else {
        Ok(())
    }
}

/// Re-check the final main-frame URL after every navigation: a redirect to `file:`, `data:`,
/// `chrome:`, `devtools:` or `javascript:` must not reach a client as a successful read.
async fn final_url(cdp: &mut CdpClient, session: &str, timeout: Duration) -> ApiResult<String> {
    let raw = eval_string(cdp, session, "location.href", timeout).await?;
    validate_url(&raw)?;
    Ok(scrub(&raw))
}

/// Cap the serialized body so a base64 image plus page text can never cross the MCP 8 MiB cap.
fn fit_wire(response: &mut Value) {
    if response.to_string().len() <= MAX_WIRE_BYTES {
        return;
    }
    if response.get("screenshot_b64").is_some() {
        response["screenshot_b64"] = Value::Null;
        response["screenshot_truncated"] = Value::Bool(true);
    }
    response["truncated"] = Value::Bool(true);
}

/// The L1 read: one bounded, throwaway context/page. Every post-`new_page` error path still
/// disposes the target and context; a one-off counts against the same ceiling as sessions.
async fn read_once(
    inner: &mut Inner,
    request: &ReadRequest,
    timeout: Duration,
) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    if !context_fits(inner.contexts_in_use()) {
        return Err(ApiError::limit("the browser context ceiling is full"));
    }
    inner.oneoff += 1;
    let mut lease: Option<Session> = None;
    let result = async {
        let session = new_page(inner, timeout, None).await?;
        lease = Some(session.clone());
        let cdp = inner
            .cdp
            .as_mut()
            .expect("ensure_chrome establishes a CDP connection");
        let navigation = cdp
            .navigate(&session.connection, &request.url, timeout)
            .await?;
        if navigation.download || navigation.error.is_some() {
            // A download (or a navigation error) is never a successful body.
            return Err(ApiError::bad(
                if navigation.download {
                    "download_refused"
                } else {
                    "navigation_failed"
                },
                "navigation did not produce a page",
            ));
        }
        wait_ready(
            cdp,
            &session.connection,
            timeout,
            request.wait_until.as_deref(),
        )
        .await?;
        refuse_download(cdp)?;
        let final_url = final_url(cdp, &session.connection, timeout).await?;
        let title = scrub(&eval_string(cdp, &session.connection, "document.title", timeout).await?);
        let text = scrub(
            &eval_string(
                cdp,
                &session.connection,
                "document.body ? document.body.innerText : ''",
                timeout,
            )
            .await?,
        );
        let nodes = cdp.ax_tree(&session.connection, timeout).await?;

        let (text, text_cut) = truncate_str(&text, MAX_RESPONSE_BYTES);
        let (nodes, nodes_cut) = truncate_nodes(nodes, MAX_RESPONSE_BYTES);
        let mut response = json!({
            "url": final_url,
            "title": title,
            "text": text,
            "snapshot": nodes,
            "truncated": text_cut || nodes_cut,
            "sensitive": true,
            "untrusted": true,
        });
        if request.screenshot.unwrap_or(false) {
            let png = cdp.screenshot(&session.connection, timeout).await?;
            let (png, png_cut) = cap_base64(&png, MAX_SCREENSHOT_BYTES);
            let cut = response["truncated"].as_bool().unwrap_or(false) || png_cut;
            response["screenshot_b64"] = Value::String(png);
            response["screenshot_truncated"] = Value::Bool(png_cut);
            response["truncated"] = Value::Bool(cut);
            response["sensitive"] = Value::Bool(true);
        }
        fit_wire(&mut response);
        Ok(response)
    }
    .await;
    if let Some(session) = lease.as_ref() {
        dispose_page(inner, session).await;
    }
    inner.oneoff = inner.oneoff.saturating_sub(1);
    result.map(Json)
}

async fn open_session(inner: &mut Inner, owner: Option<&str>) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    // Contexts are LRU-bounded: the oldest is disposed, not the new one refused. One-off reads
    // share the ceiling, so they cannot push the browser past MAX_CONTEXTS.
    // A one-off read cannot be evicted (its caller is still waiting), so refuse instead of
    // exceeding the ceiling. Long-lived sessions are LRU-evicted below.
    if inner.oneoff > 0 && !context_fits(inner.contexts_in_use()) {
        return Err(ApiError::limit("the browser context ceiling is full"));
    }
    let at_limit = !context_fits(inner.sessions.len());
    if at_limit {
        eprintln!("browse: context limit {MAX_CONTEXTS} reached; evicting the oldest session");
    }
    let session = new_page(inner, request_timeout(None), owner).await?;
    let capability = session.capability.clone();
    let id = session.id.clone();
    let evicted = push_lru(&mut inner.sessions, session, MAX_CONTEXTS);
    if let Some(old) = evicted {
        let cdp = inner
            .cdp
            .as_mut()
            .expect("ensure_chrome establishes a CDP connection");
        let _ = cdp.close_target(&old.target, Duration::from_secs(2)).await;
        let _ = cdp
            .dispose_context(&old.context, Duration::from_secs(2))
            .await;
    }
    Ok(Json(json!({ "session": id, "capability": capability })))
}

async fn navigate_session(
    inner: &mut Inner,
    sid: &str,
    caller: &Caller,
    url: &str,
    timeout: Duration,
) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    let session = session_clone(inner, sid, caller)?;
    let cdp = inner
        .cdp
        .as_mut()
        .expect("ensure_chrome establishes a CDP connection");
    let navigation = cdp.navigate(&session.connection, url, timeout).await?;
    if navigation.download {
        return Err(ApiError::bad(
            "download_refused",
            "the navigation turned into a download",
        ));
    }
    wait_ready(cdp, &session.connection, timeout, None).await?;
    refuse_download(cdp)?;
    // Use the post-navigation URL, not the requested one: redirects are policy-relevant too.
    let final_url = final_url(cdp, &session.connection, timeout).await?;
    let title = scrub(&eval_string(cdp, &session.connection, "document.title", timeout).await?);
    let status = if navigation.error.is_some() { 0 } else { 200 };
    Ok(Json(json!({
        "url": final_url,
        "title": title,
        "status": status,
        "untrusted": true,
    })))
}

async fn snapshot_session(
    inner: &mut Inner,
    sid: &str,
    caller: &Caller,
    timeout: Duration,
) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    let session = session_clone(inner, sid, caller)?;
    let cdp = inner.cdp.as_mut().expect("a CDP connection exists");
    let nodes = cdp.ax_tree(&session.connection, timeout).await?;
    let url = final_url(cdp, &session.connection, timeout).await?;
    let title = scrub(&eval_string(cdp, &session.connection, "document.title", timeout).await?);
    let (nodes, truncated) = truncate_nodes(nodes, MAX_RESPONSE_BYTES);
    Ok(Json(json!({
        "url": url,
        "title": title,
        "nodes": nodes,
        "truncated": truncated,
        "sensitive": true,
        "untrusted": true,
    })))
}

async fn click_session(
    inner: &mut Inner,
    sid: &str,
    caller: &Caller,
    reference: &str,
    timeout: Duration,
) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    let session = session_clone(inner, sid, caller)?;
    let cdp = inner.cdp.as_mut().expect("a CDP connection exists");
    let spot = cdp
        .box_for_ref(&session.connection, reference, timeout)
        .await?;
    cdp.click(&session.connection, spot, timeout).await?;
    refuse_download(cdp)?;
    // A click can be a main-frame navigation; apply the same final-URL policy.
    final_url(cdp, &session.connection, timeout).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn type_session(
    inner: &mut Inner,
    sid: &str,
    caller: &Caller,
    request: &TypeRequest,
    timeout: Duration,
) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    let session = session_clone(inner, sid, caller)?;
    let cdp = inner.cdp.as_mut().expect("a CDP connection exists");
    cdp.type_text(
        &session.connection,
        &request.reference,
        &request.text,
        request.submit.unwrap_or(false),
        timeout,
    )
    .await?;
    refuse_download(cdp)?;
    Ok(Json(json!({ "ok": true })))
}

async fn eval_session(
    inner: &mut Inner,
    sid: &str,
    caller: &Caller,
    expr: &str,
    timeout: Duration,
) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    let session = session_clone(inner, sid, caller)?;
    let cdp = inner.cdp.as_mut().expect("a CDP connection exists");
    let evaluated = cdp.evaluate(&session.connection, expr, timeout).await?;
    let mut value = scrub_value(&evaluated.value);
    let mut truncated = false;
    if value.to_string().len() > MAX_RESPONSE_BYTES {
        let (text, cut) = truncate_str(&value.to_string(), MAX_RESPONSE_BYTES);
        truncated = cut;
        value = Value::String(text);
    }
    Ok(Json(json!({
        "value": value,
        "kind": evaluated.kind,
        "truncated": truncated,
        "sensitive": true,
        "untrusted": true,
    })))
}

async fn screenshot_session(
    inner: &mut Inner,
    sid: &str,
    caller: &Caller,
    timeout: Duration,
) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    let session = session_clone(inner, sid, caller)?;
    let cdp = inner.cdp.as_mut().expect("a CDP connection exists");
    let png = cdp.screenshot(&session.connection, timeout).await?;
    let (png, png_cut) = cap_base64(&png, MAX_SCREENSHOT_BYTES);
    let mut response = json!({
        "png_b64": png,
        "screenshot_truncated": png_cut,
        "sensitive": true,
    });
    fit_wire(&mut response);
    Ok(Json(response))
}

fn session_clone(inner: &Inner, sid: &str, caller: &Caller) -> ApiResult<Session> {
    inner
        .authorized_session(sid, caller)
        .cloned()
        .ok_or_else(|| ApiError::not_found("session_not_found", "no such session"))
}

/// Create a context and its one page. A session can hold at most `MAX_PAGES_PER_CONTEXT` pages.
async fn new_page(inner: &mut Inner, timeout: Duration, owner: Option<&str>) -> ApiResult<Session> {
    let cdp = inner
        .cdp
        .as_mut()
        .expect("ensure_chrome establishes a CDP connection");
    let context = cdp.create_browser_context(timeout).await?;
    let target = cdp
        .create_target("about:blank", Some(&context), timeout)
        .await?;
    let connection = cdp.attach(&target, timeout).await?;
    // Deny before the first navigation. A download event can never be a legitimate tool result.
    cdp.deny_downloads(&connection, timeout).await?;
    inner.next_session += 1;
    let pages = 1;
    if !page_fits(pages) {
        // Defensive: the per-context contract is one page per session today. A future change that
        // adds a second page would hit the cap here rather than silently exceeding it.
        let _ = cdp.close_target(&target, Duration::from_secs(2)).await;
        let _ = cdp.dispose_context(&context, Duration::from_secs(2)).await;
        return Err(ApiError::limit("a context cannot hold more than 2 pages"));
    }
    let mut entropy = [0u8; 32];
    OsRng.fill_bytes(&mut entropy);
    let capability = entropy
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    Ok(Session {
        id: format!("s-{}-{:016x}", std::process::id(), random_u64()),
        context,
        target,
        connection,
        pages,
        capability,
        owner: owner.map(str::to_owned),
    })
}

async fn dispose_page(inner: &mut Inner, session: &Session) {
    if let Some(cdp) = inner.cdp.as_mut() {
        let _ = cdp
            .close_target(&session.target, Duration::from_secs(2))
            .await;
        let _ = cdp
            .dispose_context(&session.context, Duration::from_secs(2))
            .await;
    }
}

/// The pure deadline decision the supervisor applies on every tick. Keeping it side-effect-free
/// lets the paused-clock tests assert the 60 s idle and 15 min hard edges directly.
fn drain_reason(inner: &Inner, now: Instant) -> Option<&'static str> {
    if matches!(
        inner.lifecycle,
        Lifecycle::Draining | Lifecycle::Stopped | Lifecycle::Failed
    ) {
        return None;
    }
    if now >= inner.hard_deadline {
        return Some("hard_lifetime");
    }
    if inner.idle() && inner.idle_deadline.is_some_and(|deadline| now >= deadline) {
        return Some("idle_timeout");
    }
    None
}

/// A recovered browser owns none of the sessions/contexts created against the dead process.
/// Clearing them also re-arms the idle timer, so recovery cannot leave a permanently-live broker.
fn recover_browser(inner: &mut Inner) {
    inner.sessions.clear();
    inner.oneoff = 0;
    inner.lifecycle = Lifecycle::Serving;
    inner.idle_deadline = None;
    inner.settle_idle();
}

/// The supervisor: idle, hard lifetime, and the single crash retry, all on tokio's clock so a
/// paused test can advance time without sleeping.
async fn supervise(
    shared: Arc<Mutex<Inner>>,
    stopping: watch::Sender<bool>,
    mut stop_rx: watch::Receiver<bool>,
) {
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    let reason = loop {
        tokio::select! {
            _ = tick.tick() => {}
            changed = stop_rx.changed() => {
                if changed.is_err() || *stop_rx.borrow_and_update() {
                    break "shutdown";
                }
            }
        }
        let mut inner = shared.lock().await;
        if matches!(
            inner.lifecycle,
            Lifecycle::Draining | Lifecycle::Stopped | Lifecycle::Failed
        ) {
            continue;
        }
        let now = Instant::now();
        if let Some(reason) = drain_reason(&inner, now) {
            break reason;
        }
        let crashed = inner
            .chrome
            .as_mut()
            .is_some_and(|chrome| matches!(chrome.child.try_wait(), Ok(Some(_))));
        if crashed {
            if inner.crash_retries < CRASH_RETRIES {
                inner.crash_retries += 1;
                inner.chrome = None;
                inner.cdp = None;
                inner.lifecycle = Lifecycle::Recovering;
                match inner.ensure_chrome().await {
                    Ok(()) => {
                        // Every context and session belonged to the dead browser. Leaving them
                        // behind would keep `idle()` false forever and hand stale ids to callers.
                        recover_browser(&mut inner);
                    }
                    Err(error) => {
                        inner.fail("browser_crashed", error.message);
                        break "browser_crashed";
                    }
                }
            } else {
                inner.fail("browser_crashed", "the browser exited a second time");
                break "browser_crashed";
            }
        }
    };
    let mut inner = shared.lock().await;
    inner.begin_drain(reason);
    let _ = stopping.send(true);
}

/// `SUMMRISE_CHROME` (development) → managed pack → system browser only when explicitly allowed.
/// The system branch calls the existing `discover_chrome` so both paths resolve the same names.
fn resolve_chrome(install: &Path) -> ApiResult<PathBuf> {
    let configured = std::env::var_os("SUMMRISE_CHROME");
    let allow_system = std::env::var(ALLOW_SYSTEM_ENV).ok().as_deref() == Some("1");
    resolve_chrome_with(install, configured.as_deref(), allow_system)
}

/// Test-only seam: pin the two environment inputs so a missing-pack test cannot accidentally take
/// the configured or system-browser branch on a host that has Chrome. Production still resolves
/// from the environment above; no runtime behavior changes.
#[cfg(test)]
fn resolve_chrome_without_fallback(install: &Path) -> ApiResult<PathBuf> {
    resolve_chrome_with(install, None, false)
}

fn resolve_chrome_with(
    install: &Path,
    configured: Option<&OsStr>,
    allow_system: bool,
) -> ApiResult<PathBuf> {
    let managed = install.join("browser").join("current");
    for name in [
        "chrome-headless-shell.exe",
        "chrome.exe",
        "chrome-headless-shell",
        "chrome",
        "Chromium",
    ] {
        let candidate = managed.join(name);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    if let Some(configured) = configured {
        let candidate = PathBuf::from(configured);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    if allow_system {
        if let Some(candidate) = crate::capabilities::browser::discover_chrome(None) {
            return Ok(candidate);
        }
    }
    Err(ApiError::unavailable(
        "browser_pack_missing",
        "no managed chrome-headless-shell under <install>/browser/current",
    )
    .with_detail(format!(
        "searched {}; set {ALLOW_SYSTEM_ENV}=1 to allow a system browser",
        managed.display()
    )))
}

fn chrome_args(executable: &Path, port: u16, profile: &Path) -> Vec<OsString> {
    let mut args = Vec::new();
    // chrome-headless-shell is already headless; full Chrome needs the flag and rejects nothing
    // when it is given. Both spellings are covered by the same test the capability uses.
    let name = executable
        .file_name()
        .map(|value| value.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if !name
        .trim_end_matches(".exe")
        .ends_with("chrome-headless-shell")
    {
        args.push(OsString::from("--headless=new"));
    }
    for flag in [
        format!("--remote-debugging-port={port}"),
        format!("--user-data-dir={}", profile.display()),
        "--window-size=1280,800".to_owned(),
        "--force-device-scale-factor=1".to_owned(),
        "--no-first-run".to_owned(),
        "--no-default-browser-check".to_owned(),
        "--disable-gpu".to_owned(),
        "--disable-background-networking".to_owned(),
        "--disable-component-update".to_owned(),
        "--disable-default-apps".to_owned(),
        "--mute-audio".to_owned(),
        "--disable-features=Translate,MediaRouter".to_owned(),
    ] {
        args.push(OsString::from(flag));
    }
    // The broker only ever launches its own managed/service browser, never a user's session.
    if cfg!(unix) {
        args.push(OsString::from("--no-sandbox"));
    }
    args
}

fn free_port() -> std::io::Result<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    Ok(listener.local_addr()?.port())
}

async fn wait_for_endpoint(port: u16, timeout: Duration) -> ApiResult<String> {
    // A socket that accepts but never answers must not defeat the readiness budget. Bound both
    // the HTTP client and the whole polling loop, then check the deadline around every await.
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_millis(1_000))
        .timeout(timeout)
        .build()
        .map_err(|error| ApiError::unavailable("browser_launch_failed", error.to_string()))?;
    let url = format!("http://127.0.0.1:{port}/json/version");
    let deadline = Instant::now() + timeout;
    let poll = async {
        loop {
            if let Ok(response) = client.get(&url).send().await {
                if let Ok(bytes) = response.bytes().await {
                    if let Ok(body) = serde_json::from_slice::<Value>(&bytes) {
                        if let Some(endpoint) = body
                            .get("webSocketDebuggerUrl")
                            .and_then(Value::as_str)
                            .filter(|value| !value.is_empty())
                        {
                            return Some(endpoint.to_owned());
                        }
                    }
                }
            }
            if Instant::now() >= deadline {
                return None;
            }
            tokio::time::sleep(
                Duration::from_millis(25).min(deadline.saturating_duration_since(Instant::now())),
            )
            .await;
        }
    };
    match tokio::time::timeout(timeout, poll).await {
        Ok(Some(endpoint)) => Ok(endpoint),
        _ => Err(ApiError::unavailable(
            "browser_launch_failed",
            "chrome did not open its debugger endpoint in time",
        )),
    }
}

/// The one URL policy: scheme, host, private/link-local ranges and an operator allowlist hook.
/// Loopback (the device panel) is always allowed; `SUMMRISE_BROWSE_ALLOW_HOSTS` adds more hosts.
fn validate_url(url: &str) -> ApiResult<()> {
    let extra = std::env::var(ALLOW_HOSTS_ENV)
        .unwrap_or_default()
        .split([',', ' ', ';'])
        .filter(|host| !host.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    validate_url_with(url, &extra)
}

fn validate_url_with(url: &str, extra_hosts: &[String]) -> ApiResult<()> {
    let lower = url.to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return Err(ApiError::bad(
            "url_scheme",
            "only http and https URLs are allowed (file:, data:, chrome:, devtools: and javascript: are refused)",
        ));
    }
    let parsed = reqwest::Url::parse(url)
        .map_err(|_| ApiError::bad("url_policy", "the URL could not be parsed"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ApiError::bad(
            "url_policy",
            "URL credentials are not allowed",
        ));
    }
    let host = parsed
        .host_str()
        .filter(|host| !host.is_empty())
        .ok_or_else(|| ApiError::bad("url_policy", "the URL has no host"))?;
    let host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    // "Device itself" means the panel/CDP bind addresses only. IpAddr::is_loopback() would
    // admit all of 127.0.0.0/8 (and every IPv6 loopback), which this policy classifies as
    // private and must refuse unless explicitly allowed.
    let loopback =
        host == "localhost" || host.ends_with(".localhost") || host == "127.0.0.1" || host == "::1";
    let listed = extra_hosts
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(&host));
    if private_or_link_local(&host) && !loopback && !listed {
        return Err(ApiError::bad(
            "url_host",
            "private, link-local or metadata addresses are refused unless explicitly allowed",
        ));
    }
    // An operator allowlist is a ceiling, not just extra examples: a public host outside it is
    // refused when one is configured. With no list, public HTTP(S) hosts remain reachable.
    if !extra_hosts.is_empty() && !loopback && !listed {
        return Err(ApiError::bad(
            "url_host",
            "the host is not on the browse allowlist",
        ));
    }
    Ok(())
}

fn private_or_link_local(host: &str) -> bool {
    let Ok(address) = host.parse::<IpAddr>() else {
        return false;
    };
    match address {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            a == 0
                || a == 10
                || a == 127
                || a >= 224
                || (a == 169 && b == 254)
                || (a == 172 && (16..=31).contains(&b))
                || (a == 192 && b == 168)
                || (a == 100 && (64..=127).contains(&b))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4() {
                return private_or_link_local(&v4.to_string());
            }
            let first = v6.segments()[0];
            v6.is_loopback()
                || v6.is_unspecified()
                || first & 0xfe00 == 0xfc00
                || first & 0xffc0 == 0xfe80
        }
    }
}

async fn wait_ready(
    cdp: &mut CdpClient,
    session: &str,
    timeout: Duration,
    wait_until: Option<&str>,
) -> Result<(), CdpError> {
    let deadline = Instant::now() + timeout;
    loop {
        let state = eval_string(cdp, session, "document.readyState", timeout).await?;
        if state == "complete" {
            break;
        }
        if Instant::now() >= deadline {
            // Design §4: stop the loader before the caller closes the target.
            let _ = cdp.stop_loading(session, Duration::from_secs(1)).await;
            return Err(CdpError::Timeout {
                method: "Page.navigate".to_owned(),
                timeout_ms: timeout.as_millis() as u64,
            });
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if wait_until == Some("networkidle") {
        let quiet = Duration::from_millis(250);
        let remaining = deadline
            .saturating_duration_since(Instant::now())
            .min(quiet);
        if !remaining.is_zero() {
            tokio::time::sleep(remaining).await;
        }
    }
    Ok(())
}

async fn eval_string(
    cdp: &mut CdpClient,
    session: &str,
    expression: &str,
    timeout: Duration,
) -> Result<String, CdpError> {
    let evaluated = cdp.evaluate(session, expression, timeout).await?;
    Ok(evaluated
        .value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_default())
}

fn truncate_nodes(nodes: Vec<AxNode>, max_bytes: usize) -> (Vec<Value>, bool) {
    let mut kept = Vec::new();
    let mut bytes = 0;
    let mut truncated = false;
    for node in nodes {
        let value = json!({
            "role": scrub(&node.role),
            "name": scrub(&node.name),
            "value": node.value.as_deref().map(scrub),
            "ref": node.reference,
            "box": node.box_.map(|spot| json!({
                "x": spot.x, "y": spot.y, "width": spot.width, "height": spot.height,
            })),
        });
        let size = value.to_string().len();
        if bytes + size > max_bytes {
            truncated = true;
            break;
        }
        bytes += size;
        kept.push(value);
    }
    (kept, truncated)
}

fn random_u64() -> u64 {
    OsRng.next_u64()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn instant_ms(instant: Instant) -> u64 {
    let now = Instant::now();
    match instant.checked_duration_since(now) {
        Some(remaining) => now_ms().saturating_add(remaining.as_millis() as u64),
        None => now_ms().saturating_sub(now.duration_since(instant).as_millis() as u64),
    }
}

/// Working set in MiB. A failure reports 0: health stays renderable on kernels without `statm`.
fn rss_mb() -> u64 {
    #[cfg(unix)]
    {
        if let Ok(statm) = fs::read_to_string("/proc/self/statm") {
            if let Some(pages) = statm
                .split_whitespace()
                .nth(1)
                .and_then(|v| v.parse::<u64>().ok())
            {
                return pages.saturating_mul(4096) / (1024 * 1024);
            }
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request as HttpRequest;
    use std::sync::Mutex as StdMutex;
    use tower::ServiceExt;

    fn test_state(token: &str) -> AppState {
        let (stopping, _) = watch::channel(false);
        AppState {
            inner: Arc::new(Mutex::new(Inner::new(
                PathBuf::from("/tmp/browse-test"),
                PathBuf::from("/tmp/install"),
            ))),
            token: token.to_owned(),
            stopping,
        }
    }

    fn authorized(token: &str, uri: &str) -> HttpRequest<Body> {
        HttpRequest::builder()
            .uri(uri)
            .header(TOKEN_HEADER, token)
            .body(Body::empty())
            .expect("the request is well formed")
    }

    #[tokio::test]
    async fn browse_token_auth_rejects_missing_and_wrong_tokens() {
        let app = router(test_state("s3cret"));

        let missing = HttpRequest::builder()
            .uri("/health")
            .body(Body::empty())
            .expect("the request is well formed");
        let response = app
            .clone()
            .oneshot(missing)
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let response = app
            .clone()
            .oneshot(authorized("wrong", "/health"))
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let response = app
            .oneshot(authorized("s3cret", "/health"))
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn browse_health_reports_the_contract_fields() {
        let state = test_state("t");
        {
            let mut inner = state.inner.lock().await;
            inner.lifecycle = Lifecycle::Ready;
            inner.sessions.push_back(Session {
                id: "s-1".to_owned(),
                context: "c-1".to_owned(),
                target: "t-1".to_owned(),
                connection: "ses-1".to_owned(),
                pages: 1,
                capability: "cap-1".to_owned(),
                owner: Some("owner-1".to_owned()),
            });
        }
        let response = router(state)
            .oneshot(authorized("t", "/health"))
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("the body is readable");
        let value: Value = serde_json::from_slice(&body).expect("health is JSON");
        assert_eq!(value["state"], "ready");
        assert_eq!(value["contexts"], 1);
        assert_eq!(value["pages"], 1);
        assert_eq!(value["pid"], std::process::id());
        assert!(value["started_at_ms"].is_u64());
        assert!(value["rss_mb"].is_u64());
        assert!(value["last_error"].is_null());
    }

    #[tokio::test]
    async fn browse_unknown_session_returns_404_after_lazy_connect() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("the fake endpoint binds");
        let port = listener
            .local_addr()
            .expect("a bound listener has a port")
            .port();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("the client connects");
            let _socket = tokio_tungstenite::accept_async(stream)
                .await
                .expect("the WebSocket handshake succeeds");
            tokio::time::sleep(Duration::from_secs(2)).await;
        });

        let state = test_state("t");
        state.inner.lock().await.endpoint = Some(format!("ws://127.0.0.1:{port}"));
        let request = HttpRequest::builder()
            .method("POST")
            .uri("/session/s-missing/snapshot")
            .header(TOKEN_HEADER, "t")
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .expect("the request is well formed");
        let response = router(state)
            .oneshot(request)
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        server.abort();
    }

    #[tokio::test]
    async fn browse_state_machine_moves_starting_to_serving_to_idle() {
        let mut inner = Inner::new(PathBuf::from("/tmp/d"), PathBuf::from("/tmp/i"));
        assert_eq!(inner.lifecycle, Lifecycle::Starting);
        inner.acquire();
        assert_eq!(inner.lifecycle, Lifecycle::Serving);
        assert!(inner.idle_deadline.is_none());
        inner.release();
        assert_eq!(inner.lifecycle, Lifecycle::Idle);
        let deadline = inner.idle_deadline.expect("idle starts a 60 s clock");
        assert!(deadline.duration_since(Instant::now()) <= IDLE_TIMEOUT);
        inner.acquire();
        assert_eq!(inner.lifecycle, Lifecycle::Serving);
        assert!(inner.idle_deadline.is_none());
        inner.fail("browser_crashed", "twice");
        assert_eq!(inner.lifecycle, Lifecycle::Failed);
    }

    #[tokio::test]
    async fn browse_idle_timer_drains_after_sixty_seconds_with_a_paused_clock() {
        tokio::time::pause();
        let state = test_state("t");
        {
            let mut inner = state.inner.lock().await;
            inner.lifecycle = Lifecycle::Idle;
            inner.idle_deadline = Some(Instant::now() + IDLE_TIMEOUT);
        }
        tokio::time::advance(IDLE_TIMEOUT - Duration::from_secs(1)).await;
        assert_eq!(
            drain_reason(&*state.inner.lock().await, Instant::now()),
            None
        );
        tokio::time::advance(Duration::from_secs(2)).await;
        assert_eq!(
            drain_reason(&*state.inner.lock().await, Instant::now()),
            Some("idle_timeout")
        );
    }

    #[tokio::test]
    async fn browse_hard_lifetime_drains_even_with_an_open_session() {
        tokio::time::pause();
        let state = test_state("t");
        {
            let mut inner = state.inner.lock().await;
            inner.hard_deadline = Instant::now() + Duration::from_secs(10);
            inner.sessions.push_back(Session {
                id: "s-open".to_owned(),
                context: "c".to_owned(),
                target: "t".to_owned(),
                connection: "ses".to_owned(),
                pages: 1,
                capability: "cap-open".to_owned(),
                owner: None,
            });
        }
        tokio::time::advance(Duration::from_secs(9)).await;
        assert_eq!(
            drain_reason(&*state.inner.lock().await, Instant::now()),
            None
        );
        tokio::time::advance(Duration::from_secs(2)).await;
        assert_eq!(
            drain_reason(&*state.inner.lock().await, Instant::now()),
            Some("hard_lifetime")
        );
    }

    #[test]
    fn browse_page_limit_rejects_the_third_page() {
        assert!(page_fits(1));
        assert!(!page_fits(2));
        assert_eq!(
            ApiError::limit("a context cannot hold more than 2 pages").status,
            StatusCode::CONFLICT
        );
    }

    #[test]
    fn browse_headless_flags_and_url_validation() {
        let args = chrome_args(
            Path::new("/install/browser/current/chrome-headless-shell.exe"),
            9222,
            Path::new("/tmp/profile"),
        );
        let joined = args
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(!joined.contains("--headless=new"));
        assert!(joined.contains("--remote-debugging-port=9222"));
        let full = chrome_args(
            Path::new("/usr/bin/google-chrome"),
            9223,
            Path::new("/tmp/profile"),
        );
        assert!(full.iter().any(|arg| arg == "--headless=new"));

        assert!(validate_url("https://example.test").is_ok());
        assert!(validate_url("data:text/html,hi").is_err());
        assert!(validate_url("file:///etc/passwd").is_err());
    }

    /// A moved-aside pack must surface one exact code on the broker's JSON error contract. The
    /// no-fallback seam pins the resolver's two environment inputs, so no host Chrome or inherited
    /// override can turn this into a successful browse answer.
    #[tokio::test]
    async fn browse_missing_pack_pins_the_api_error_code() {
        use crate::test_support::TempDir;

        let dir = TempDir::new("pack-missing-code");
        let install = dir.join("install");
        let data = dir.join("data");
        fs::create_dir_all(&install).expect("the install root is creatable");
        fs::create_dir_all(&data).expect("the data root is creatable");

        // Simulate the drill: the managed pack is moved aside, browser/current is gone.
        let aside = install.join("browser").join(".pack-pre-test");
        fs::create_dir_all(&aside).expect("the moved-aside pack is creatable");
        fs::write(aside.join("chrome-headless-shell.exe"), b"not a browser")
            .expect("the moved-aside executable is writable");

        let error = resolve_chrome_without_fallback(&install)
            .expect_err("a missing pack with no fallback is a pack-missing error");
        assert_eq!(error.status, StatusCode::SERVICE_UNAVAILABLE);

        let response = error.into_response();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("the error body is readable");
        let value: Value = serde_json::from_slice(&body).expect("the error body is JSON");
        assert_eq!(value["error"]["code"], "browser_pack_missing");
        assert_eq!(value.as_object().expect("an error object").len(), 1);
        assert_eq!(
            value["error"].as_object().expect("an error object").len(),
            3
        );
        assert!(value["error"]["message"]
            .as_str()
            .expect("a message")
            .contains("no managed chrome-headless-shell"));
        assert!(value["error"]["detail"]
            .as_str()
            .expect("a detail")
            .replace('\\', "/")
            .contains("browser/current"));

        // No side effects: no browser launched, no profile staged, no browse answer accepted.
        assert!(!install.join("browser").join("current").exists());
        assert_eq!(fs::read_dir(&data).expect("the data root").count(), 0);
        assert!(aside.join("chrome-headless-shell.exe").is_file());
    }

    /// The 84T drill's F1 at the resolver level: the pack is moved aside while the broker runs,
    /// then restored byte-exactly. Resolution is per call, so the next lookup must see the
    /// restored pack with no process restart, and a genuinely missing pack must keep the exact
    /// `browser_pack_missing` code.
    #[tokio::test]
    async fn browse_restored_pack_is_found_without_a_restart() {
        use crate::test_support::TempDir;

        let dir = TempDir::new("pack-restored");
        let install = dir.join("install");
        let current = install.join("browser").join("current");
        fs::create_dir_all(&install).expect("the install root is creatable");

        // The drill's step 7: the managed pack is moved aside, browser/current is gone.
        let missing = resolve_chrome_without_fallback(&install)
            .expect_err("a missing pack with no fallback is a pack-missing error");
        assert_eq!(missing.code, "browser_pack_missing");
        assert_eq!(missing.status, StatusCode::SERVICE_UNAVAILABLE);

        // The drill's step 11: the whole pack tree is restored byte-exactly. The resolver only
        // needs the executable, so one restored file is the same state it reads.
        fs::create_dir_all(&current).expect("the restored pack directory is creatable");
        let executable = current.join("chrome-headless-shell.exe");
        fs::write(&executable, b"not a browser").expect("the restored executable is writable");

        // The drill's step 12 without the restart: the very next lookup resolves the pack.
        assert_eq!(
            resolve_chrome_without_fallback(&install).expect("the restored pack resolves"),
            executable
        );
    }

    /// The broker is a child of the device, and on a versioned install the device runs from
    /// `<install>/versions/<name>/`. The broker's own executable directory is therefore NOT the
    /// install root: the device must pass the root it was started with, or
    /// `<install>/browser/current` is looked for under the versions directory forever.
    #[test]
    fn browse_install_argument_is_the_device_install_root() {
        let args = [
            OsString::from("--port"),
            OsString::from("0"),
            OsString::from("--data"),
            OsString::from("/data/dir"),
            OsString::from("--install"),
            OsString::from(r"E:\Program Files\Summrise"),
        ];
        let parsed = parse_args(&args).expect("the broker accepts --install");
        assert_eq!(parsed.port, 0);
        assert_eq!(parsed.data, PathBuf::from("/data/dir"));
        assert_eq!(
            parsed.install,
            Some(PathBuf::from(r"E:\Program Files\Summrise"))
        );
    }

    /// A flat install keeps working without the new argument: the broker falls back to its own
    /// executable directory, which on a flat layout is the install root.
    #[test]
    fn browse_install_argument_is_optional_for_a_flat_install() {
        let args = [
            OsString::from("--port"),
            OsString::from("0"),
            OsString::from("--data"),
            OsString::from("/data/dir"),
        ];
        let parsed = parse_args(&args).expect("--install is optional");
        assert_eq!(parsed.install, None);
    }

    /// Without the argument, the fallback must still find a versioned install's root: the broker
    /// runs from `<install>/versions/<name>/` exactly like the device that spawned it.
    #[test]
    fn browse_fallback_install_root_skips_the_version_directory() {
        use crate::test_support::TempDir;

        let dir = TempDir::new("versioned-install");
        let install = dir.join("Summrise");
        let version = install.join("versions").join("2.0.46");
        fs::create_dir_all(&version).expect("the version directory is creatable");
        fs::write(install.join("current.txt"), "2.0.46").expect("the pointer is writable");

        let exe = version.join("summrise-device.exe");
        assert_eq!(install_root(None, Some(&exe)), install);
        assert_eq!(
            install_root(Some(PathBuf::from("/given")), Some(&exe)),
            PathBuf::from("/given"),
            "an explicit install root wins"
        );
    }

    /// A scripted CDP endpoint that answers by method, so every broker test can assert both its
    /// HTTP result and the frames the browser actually received.
    #[derive(Clone)]
    struct FakeCdp {
        final_url: String,
        navigate: Value,
        screenshot: String,
    }

    impl Default for FakeCdp {
        fn default() -> Self {
            Self {
                final_url: "https://example.test/".to_owned(),
                navigate: json!({ "frameId": "f1" }),
                screenshot: "aGVsbG8=".to_owned(),
            }
        }
    }

    async fn fake_cdp(
        config: FakeCdp,
    ) -> (
        String,
        Arc<StdMutex<Vec<Value>>>,
        tokio::task::JoinHandle<()>,
    ) {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("the fake CDP server binds");
        let port = listener.local_addr().expect("bound").port();
        let recorded = Arc::new(StdMutex::new(Vec::new()));
        let writer = recorded.clone();
        let handle = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("the broker connects");
            let mut socket = tokio_tungstenite::accept_async(stream)
                .await
                .expect("the WebSocket handshake succeeds");
            while let Some(Ok(Message::Text(text))) = socket.next().await {
                let request: Value = serde_json::from_str(text.as_str()).expect("valid JSON-RPC");
                writer
                    .lock()
                    .expect("the recorder is not poisoned")
                    .push(request.clone());
                let method = request["method"].as_str().unwrap_or("");
                let expression = request["params"]["expression"].as_str().unwrap_or("");
                let result = match method {
                    "Target.createBrowserContext" => json!({ "browserContextId": "ctx-1" }),
                    "Target.createTarget" => json!({ "targetId": "tab-1" }),
                    "Target.attachToTarget" => json!({ "sessionId": "ses-1" }),
                    "Page.navigate" => config.navigate.clone(),
                    "Runtime.evaluate" => {
                        let value = match expression {
                            "document.readyState" => "complete".to_owned(),
                            "location.href" => config.final_url.clone(),
                            "document.title" => "a title".to_owned(),
                            _ if expression.contains("innerText") => {
                                "page text srm_leaked123".to_owned()
                            }
                            _ => String::new(),
                        };
                        json!({ "result": { "type": "string", "value": value } })
                    }
                    "Accessibility.getFullAXTree" => json!({ "nodes": [] }),
                    "Page.captureScreenshot" => json!({ "data": config.screenshot }),
                    _ => json!({}),
                };
                let reply = json!({ "id": request["id"], "result": result });
                socket
                    .send(Message::text(reply.to_string()))
                    .await
                    .expect("the reply is sent");
            }
        });
        (format!("ws://127.0.0.1:{port}"), recorded, handle)
    }

    fn frames(recorded: &Arc<StdMutex<Vec<Value>>>) -> Vec<Value> {
        recorded
            .lock()
            .expect("the recorder is not poisoned")
            .clone()
    }

    fn post_session(
        uri: &str,
        capability: Option<&str>,
        owner: Option<&str>,
        body: &str,
    ) -> HttpRequest<Body> {
        let mut builder = HttpRequest::builder()
            .method("POST")
            .uri(uri)
            .header(TOKEN_HEADER, "t")
            .header("content-type", "application/json");
        if let Some(capability) = capability {
            builder = builder.header(CAPABILITY_HEADER, capability);
        }
        if let Some(owner) = owner {
            builder = builder.header(OWNER_HEADER, owner);
        }
        builder
            .body(Body::from(body.to_owned()))
            .expect("the request is well formed")
    }

    async fn body_value(response: Response) -> Value {
        let bytes = axum::body::to_bytes(response.into_body(), 16 * 1024 * 1024)
            .await
            .expect("the body is readable");
        serde_json::from_slice(&bytes).expect("the body is JSON")
    }

    #[tokio::test]
    async fn browse_errors_and_health_last_error_are_scrubbed() {
        let error = ApiError::unavailable(
            "browser_crashed",
            "CDP srm_deadbeef Authorization: Bearer sk-1234 x-summrise-browse: srm_abc",
        );
        let wire = body_value(error.into_response()).await.to_string();
        assert!(!wire.contains("srm_deadbeef"));
        assert!(!wire.contains("srm_abc"));
        assert!(!wire.contains("sk-1234"));

        let state = test_state("t");
        state.inner.lock().await.last_error = Some(json!({
            "message": "open srm_deadbeef with Authorization: Bearer srm_abc",
        }));
        let health = body_value(
            router(state)
                .oneshot(authorized("t", "/health"))
                .await
                .expect("the router answers"),
        )
        .await;
        let wire = health["last_error"].to_string();
        assert!(!wire.contains("srm_deadbeef"));
        assert!(!wire.contains("srm_abc"));
    }

    #[tokio::test]
    async fn browse_session_capability_and_owner_block_foreign_callers() {
        let (url, _recorded, server) = fake_cdp(FakeCdp::default()).await;
        let state = test_state("t");
        state.inner.lock().await.endpoint = Some(url);
        let app = router(state);

        let opened = body_value(
            app.clone()
                .oneshot(post_session("/session/open", None, Some("caller-a"), "{}"))
                .await
                .expect("the router answers"),
        )
        .await;
        let sid = opened["session"].as_str().expect("a session id").to_owned();
        let capability = opened["capability"]
            .as_str()
            .expect("a capability is returned at open")
            .to_owned();

        let uri = format!("/session/{sid}/snapshot");
        for (label, cap, owner) in [
            ("missing capability", None, Some("caller-a")),
            ("wrong capability", Some("wrong"), Some("caller-a")),
            ("foreign owner", Some(capability.as_str()), Some("caller-b")),
        ] {
            let response = app
                .clone()
                .oneshot(post_session(&uri, cap, owner, ""))
                .await
                .expect("the router answers");
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{label}");
        }
        let foreign = format!("/session/s-foreign-{sid}/snapshot");
        let response = app
            .clone()
            .oneshot(post_session(
                &foreign,
                Some(&capability),
                Some("caller-a"),
                "",
            ))
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::NOT_FOUND);

        let response = app
            .oneshot(post_session(&uri, Some(&capability), Some("caller-a"), ""))
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::OK);
        let body = body_value(response).await;
        assert_eq!(body["untrusted"], true);
        assert_eq!(body["sensitive"], true);
        server.abort();
    }

    #[tokio::test]
    async fn browse_a_navigation_that_becomes_a_download_is_refused() {
        let (url, recorded, server) = fake_cdp(FakeCdp {
            navigate: json!({ "errorText": "download started", "isDownload": true }),
            ..FakeCdp::default()
        })
        .await;
        let state = test_state("t");
        state.inner.lock().await.endpoint = Some(url);
        let app = router(state);
        let opened = body_value(
            app.clone()
                .oneshot(post_session("/session/open", None, None, "{}"))
                .await
                .expect("the router answers"),
        )
        .await;
        let sid = opened["session"].as_str().expect("a session id");
        let capability = opened["capability"].as_str().expect("a capability");
        let response = app
            .oneshot(post_session(
                &format!("/session/{sid}/navigate"),
                Some(capability),
                None,
                r#"{"url":"https://example.test/file.zip"}"#,
            ))
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            body_value(response).await["error"]["code"],
            "download_refused"
        );
        let seen = frames(&recorded);
        assert!(seen
            .iter()
            .any(|frame| frame["method"] == "Page.setDownloadBehavior"
                && frame["params"]["behavior"] == "deny"));
        server.abort();
    }

    #[test]
    fn browse_url_policy_refuses_dangerous_schemes_and_private_hosts() {
        for url in [
            "file:///etc/passwd",
            "data:text/html,hi",
            "chrome://settings",
            "devtools://devtools/bundled",
            "javascript:alert(1)",
            "http://169.254.169.254/latest/meta-data",
            "http://10.0.0.9/",
            "http://192.168.1.1/",
            "http://127.0.0.2:18081/",
            "http://user:srm_secret@example.test/",
        ] {
            assert!(
                validate_url_with(url, &[]).is_err(),
                "{url} must be refused"
            );
        }
        assert!(validate_url_with("http://localhost:18081/", &[]).is_ok());
        assert!(validate_url_with("http://127.0.0.1:18081/", &[]).is_ok());
        assert!(validate_url_with("http://[::1]:18081/", &[]).is_ok());
        assert!(validate_url_with("https://example.test/", &[]).is_ok());
        let allowed = vec!["corp.example.test".to_owned()];
        assert!(validate_url_with("https://corp.example.test/", &allowed).is_ok());
        assert!(validate_url_with("https://other.example.test/", &allowed).is_err());
        assert!(validate_url_with("http://10.0.0.9/", &allowed).is_err());
    }

    #[tokio::test]
    async fn browse_post_navigation_url_is_rechecked() {
        let (url, recorded, server) = fake_cdp(FakeCdp {
            final_url: "file:///etc/passwd".to_owned(),
            ..FakeCdp::default()
        })
        .await;
        let state = test_state("t");
        state.inner.lock().await.endpoint = Some(url);
        let response = router(state)
            .oneshot(post_session(
                "/read",
                None,
                None,
                r#"{"url":"https://example.test/"}"#,
            ))
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(body_value(response).await["error"]["code"], "url_scheme");
        let seen = frames(&recorded);
        assert!(seen.iter().any(|frame| frame["method"] == "Page.navigate"));
        server.abort();
    }

    #[tokio::test]
    async fn browse_failed_read_disposes_its_context_and_does_not_leak() {
        let (url, recorded, server) = fake_cdp(FakeCdp {
            navigate: json!({ "errorText": "net::ERR_FAILED" }),
            ..FakeCdp::default()
        })
        .await;
        let state = test_state("t");
        state.inner.lock().await.endpoint = Some(url);
        let response = router(state.clone())
            .oneshot(post_session(
                "/read",
                None,
                None,
                r#"{"url":"https://example.test/"}"#,
            ))
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(state.inner.lock().await.oneoff, 0);
        let seen = frames(&recorded);
        assert!(seen
            .iter()
            .any(|frame| frame["method"] == "Target.closeTarget"));
        assert!(seen
            .iter()
            .any(|frame| frame["method"] == "Target.disposeBrowserContext"));
        server.abort();
    }

    #[tokio::test]
    async fn browse_screenshot_is_capped_below_the_mcp_body_cap_and_marked() {
        let (url, _recorded, server) = fake_cdp(FakeCdp {
            screenshot: "A".repeat(8 * 1024 * 1024),
            ..FakeCdp::default()
        })
        .await;
        let state = test_state("t");
        state.inner.lock().await.endpoint = Some(url);
        let response = router(state)
            .oneshot(post_session(
                "/read",
                None,
                None,
                r#"{"url":"https://example.test/","screenshot":true}"#,
            ))
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 16 * 1024 * 1024)
            .await
            .expect("the body is readable");
        assert!(bytes.len() < 8 * 1024 * 1024);
        let body: Value = serde_json::from_slice(&bytes).expect("the body is JSON");
        assert_eq!(body["screenshot_truncated"], true);
        assert_eq!(body["sensitive"], true);
        assert_eq!(
            body["screenshot_b64"].as_str().expect("base64").len(),
            MAX_SCREENSHOT_BYTES
        );
        server.abort();
    }

    #[tokio::test]
    async fn browse_endpoint_wait_is_bounded_when_the_port_never_answers() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("the silent endpoint binds");
        let port = listener.local_addr().expect("bound").port();
        let silent = tokio::spawn(async move {
            let _stream = listener.accept().await.expect("a client arrives");
            tokio::time::sleep(Duration::from_secs(10)).await;
        });
        let started = std::time::Instant::now();
        let result = wait_for_endpoint(port, Duration::from_millis(200)).await;
        assert!(result.is_err());
        assert!(started.elapsed() < Duration::from_secs(2));
        silent.abort();
    }

    #[tokio::test]
    async fn browse_crash_recovery_clears_sessions_and_rearms_idle() {
        tokio::time::pause();
        let state = test_state("t");
        {
            let mut inner = state.inner.lock().await;
            inner.lifecycle = Lifecycle::Recovering;
            inner.sessions.push_back(Session {
                id: "s-stale".to_owned(),
                context: "c-stale".to_owned(),
                target: "t-stale".to_owned(),
                connection: "ses-stale".to_owned(),
                pages: 1,
                capability: "cap-stale".to_owned(),
                owner: None,
            });
            recover_browser(&mut inner);
            assert!(inner.sessions.is_empty());
            assert_eq!(inner.lifecycle, Lifecycle::Idle);
            assert!(inner.idle_deadline.is_some());
        }
        tokio::time::advance(IDLE_TIMEOUT + Duration::from_secs(1)).await;
        let inner = state.inner.lock().await;
        assert_eq!(drain_reason(&inner, Instant::now()), Some("idle_timeout"));
    }
}

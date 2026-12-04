//! The browse broker: one loopback HTTP surface, one browser tree, one state machine.
//!
//! The broker is a hidden `summrise-device` subcommand. The device passes the per-boot token in
//! `SUMMRISE_BROWSE_TOKEN`, reads `BROWSE_BROKER_READY <port>` from stdout, and then speaks the §2
//! JSON contract over 127.0.0.1 only. Chrome is started lazily on the first read/session, owned by
//! one `ChromeProcess`, and drains on idle (60 s), hard lifetime (15 min), or `/shutdown`.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::{Path as PathParam, Request, State};
use axum::http::StatusCode;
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
    context_fits, page_fits, push_lru, request_timeout, truncate_str, CHROME_READY_MS,
    CRASH_RETRIES, IDLE_TIMEOUT, MAX_CONTEXTS, MAX_RESPONSE_BYTES, MAX_SCREENSHOT_BYTES,
};

const TOKEN_ENV: &str = "SUMMRISE_BROWSE_TOKEN";
const ALLOW_SYSTEM_ENV: &str = "SUMMRISE_BROWSE_ALLOW_SYSTEM_BROWSER";
const TOKEN_HEADER: &str = "x-summrise-browse";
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
            message: message.into(),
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
        self.detail = Some(detail.into());
        self
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut error = json!({ "code": self.code, "message": self.message });
        if let Some(detail) = self.detail {
            error
                .as_object_mut()
                .expect("the error object is built as an object")
                .insert("detail".to_owned(), Value::String(detail));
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
#[derive(Clone, Debug)]
struct Session {
    id: String,
    context: String,
    target: String,
    connection: String,
    pages: usize,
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
        self.sessions.is_empty() && self.inflight == 0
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
        self.last_error = Some(json!({ "code": code, "message": message.into() }));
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
        self.last_error = Some(json!({ "reason": reason }));
        self.lifecycle = Lifecycle::Stopped;
    }

    fn session(&self, id: &str) -> Option<&Session> {
        self.sessions.iter().find(|session| session.id == id)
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
                ApiError::unavailable("browser_launch_failed", error.to_string())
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

/// Parse `--browse-broker --port <p> --data <dir>`. The token is never a command-line argument.
pub async fn from_args(args: &[OsString]) -> Result<(), String> {
    let mut port = 0u16;
    let mut data: Option<PathBuf> = None;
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
            other => return Err(format!("unexpected browse argument: {other:?}")),
        }
        index += 1;
    }
    let data = data.ok_or("--data is required")?;
    run(port, data).await
}

/// Bind loopback, announce the bound port, and serve until drained or shut down.
pub async fn run(port: u16, data: PathBuf) -> Result<(), String> {
    let token = std::env::var(TOKEN_ENV)
        .map_err(|_| format!("{TOKEN_ENV} must be set for --browse-broker"))?;
    if token.is_empty() {
        return Err(format!("{TOKEN_ENV} must not be empty"));
    }
    fs::create_dir_all(&data)
        .map_err(|error| format!("cannot create browse data directory: {error}"))?;
    let install = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));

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
    let provided = request
        .headers()
        .get(TOKEN_HEADER)
        .and_then(|value| value.to_str().ok());
    let matches = provided.is_some_and(|value| {
        let a = value.as_bytes();
        let b = state.token.as_bytes();
        let mut difference = a.len() ^ b.len();
        for (left, right) in a.iter().zip(b) {
            difference |= (left ^ right) as usize;
        }
        difference == 0
    });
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
        "last_error": inner.last_error.clone().unwrap_or(Value::Null),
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

async fn session_open(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let mut inner = state.inner.lock().await;
    inner.acquire();
    let result = open_session(&mut inner).await;
    inner.release();
    result
}

async fn session_navigate(
    State(state): State<AppState>,
    PathParam(sid): PathParam<String>,
    Json(request): Json<NavigateRequest>,
) -> ApiResult<Json<Value>> {
    validate_url(&request.url)?;
    let timeout = request_timeout(request.timeout_ms);
    let mut inner = state.inner.lock().await;
    inner.acquire();
    let result = navigate_session(&mut inner, &sid, &request.url, timeout).await;
    inner.release();
    result
}

async fn session_snapshot(
    State(state): State<AppState>,
    PathParam(sid): PathParam<String>,
) -> ApiResult<Json<Value>> {
    let timeout = request_timeout(None);
    let mut inner = state.inner.lock().await;
    inner.acquire();
    let result = snapshot_session(&mut inner, &sid, timeout).await;
    inner.release();
    result
}

async fn session_click(
    State(state): State<AppState>,
    PathParam(sid): PathParam<String>,
    Json(request): Json<RefRequest>,
) -> ApiResult<Json<Value>> {
    let timeout = request_timeout(None);
    let mut inner = state.inner.lock().await;
    inner.acquire();
    let result = click_session(&mut inner, &sid, &request.reference, timeout).await;
    inner.release();
    result
}

async fn session_type(
    State(state): State<AppState>,
    PathParam(sid): PathParam<String>,
    Json(request): Json<TypeRequest>,
) -> ApiResult<Json<Value>> {
    let timeout = request_timeout(None);
    let mut inner = state.inner.lock().await;
    inner.acquire();
    let result = type_session(&mut inner, &sid, &request, timeout).await;
    inner.release();
    result
}

async fn session_eval(
    State(state): State<AppState>,
    PathParam(sid): PathParam<String>,
    Json(request): Json<EvalRequest>,
) -> ApiResult<Json<Value>> {
    let timeout = request_timeout(None);
    let mut inner = state.inner.lock().await;
    inner.acquire();
    let result = eval_session(&mut inner, &sid, &request.expr, timeout).await;
    inner.release();
    result
}

async fn session_screenshot(
    State(state): State<AppState>,
    PathParam(sid): PathParam<String>,
) -> ApiResult<Json<Value>> {
    let timeout = request_timeout(None);
    let mut inner = state.inner.lock().await;
    inner.acquire();
    let result = screenshot_session(&mut inner, &sid, timeout).await;
    inner.release();
    result
}

async fn session_close(
    State(state): State<AppState>,
    PathParam(sid): PathParam<String>,
) -> ApiResult<Json<Value>> {
    let mut inner = state.inner.lock().await;
    let position = inner
        .sessions
        .iter()
        .position(|session| session.id == sid)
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

/// The L1 read: one throwaway context/page, captured, then disposed. No session survives the call.
async fn read_once(
    inner: &mut Inner,
    request: &ReadRequest,
    timeout: Duration,
) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    let session = new_page(inner, timeout).await?;
    let cdp = inner
        .cdp
        .as_mut()
        .expect("ensure_chrome establishes a CDP connection");
    let error = cdp
        .navigate(&session.connection, &request.url, timeout)
        .await?;
    wait_ready(
        cdp,
        &session.connection,
        timeout,
        request.wait_until.as_deref(),
    )
    .await?;
    let title = eval_string(cdp, &session.connection, "document.title", timeout).await?;
    let text = eval_string(
        cdp,
        &session.connection,
        "document.body ? document.body.innerText : ''",
        timeout,
    )
    .await?;
    let nodes = cdp.ax_tree(&session.connection, timeout).await?;

    let (text, text_cut) = truncate_str(&text, MAX_RESPONSE_BYTES);
    let (nodes, nodes_cut) = truncate_nodes(nodes, MAX_RESPONSE_BYTES);
    let mut response = json!({
        "url": request.url,
        "title": title,
        "text": text,
        "snapshot": nodes,
        "truncated": text_cut || nodes_cut || error.is_some(),
    });
    if request.screenshot.unwrap_or(false) {
        let png = cdp.screenshot(&session.connection, timeout).await?;
        if png.len() > MAX_SCREENSHOT_BYTES {
            return Err(ApiError::limit("the screenshot exceeded the 8 MiB cap"));
        }
        response["screenshot_b64"] = Value::String(png);
    }
    dispose_page(inner, &session).await;
    Ok(Json(response))
}

async fn open_session(inner: &mut Inner) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    // Contexts are LRU-bounded: the oldest is disposed, not the new one refused.
    let at_limit = !context_fits(inner.sessions.len());
    if at_limit {
        eprintln!("browse: context limit {MAX_CONTEXTS} reached; evicting the oldest session");
    }
    let session = new_page(inner, request_timeout(None)).await?;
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
    let id = inner
        .sessions
        .back()
        .expect("the new session was just pushed")
        .id
        .clone();
    Ok(Json(json!({ "session": id })))
}

async fn navigate_session(
    inner: &mut Inner,
    sid: &str,
    url: &str,
    timeout: Duration,
) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    let session = inner
        .session(sid)
        .cloned()
        .ok_or_else(|| ApiError::not_found("session_not_found", "no such session"))?;
    let cdp = inner
        .cdp
        .as_mut()
        .expect("ensure_chrome establishes a CDP connection");
    let error = cdp.navigate(&session.connection, url, timeout).await?;
    wait_ready(cdp, &session.connection, timeout, None).await?;
    let title = eval_string(cdp, &session.connection, "document.title", timeout).await?;
    let status = if error.is_some() { 0 } else { 200 };
    Ok(Json(
        json!({ "url": url, "title": title, "status": status }),
    ))
}

async fn snapshot_session(
    inner: &mut Inner,
    sid: &str,
    timeout: Duration,
) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    let session = session_clone(inner, sid)?;
    let cdp = inner.cdp.as_mut().expect("a CDP connection exists");
    let nodes = cdp.ax_tree(&session.connection, timeout).await?;
    let url = eval_string(cdp, &session.connection, "location.href", timeout).await?;
    let title = eval_string(cdp, &session.connection, "document.title", timeout).await?;
    let (nodes, truncated) = truncate_nodes(nodes, MAX_RESPONSE_BYTES);
    Ok(Json(json!({
        "url": url,
        "title": title,
        "nodes": nodes,
        "truncated": truncated,
    })))
}

async fn click_session(
    inner: &mut Inner,
    sid: &str,
    reference: &str,
    timeout: Duration,
) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    let session = session_clone(inner, sid)?;
    let cdp = inner.cdp.as_mut().expect("a CDP connection exists");
    let spot = cdp
        .box_for_ref(&session.connection, reference, timeout)
        .await?;
    cdp.click(&session.connection, spot, timeout).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn type_session(
    inner: &mut Inner,
    sid: &str,
    request: &TypeRequest,
    timeout: Duration,
) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    let session = session_clone(inner, sid)?;
    let cdp = inner.cdp.as_mut().expect("a CDP connection exists");
    cdp.type_text(
        &session.connection,
        &request.reference,
        &request.text,
        request.submit.unwrap_or(false),
        timeout,
    )
    .await?;
    Ok(Json(json!({ "ok": true })))
}

async fn eval_session(
    inner: &mut Inner,
    sid: &str,
    expr: &str,
    timeout: Duration,
) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    let session = session_clone(inner, sid)?;
    let cdp = inner.cdp.as_mut().expect("a CDP connection exists");
    let evaluated = cdp.evaluate(&session.connection, expr, timeout).await?;
    Ok(Json(
        json!({ "value": evaluated.value, "kind": evaluated.kind }),
    ))
}

async fn screenshot_session(
    inner: &mut Inner,
    sid: &str,
    timeout: Duration,
) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    let session = session_clone(inner, sid)?;
    let cdp = inner.cdp.as_mut().expect("a CDP connection exists");
    let png = cdp.screenshot(&session.connection, timeout).await?;
    if png.len() > MAX_SCREENSHOT_BYTES {
        return Err(ApiError::limit("the screenshot exceeded the 8 MiB cap"));
    }
    Ok(Json(json!({ "png_b64": png })))
}

fn session_clone(inner: &Inner, sid: &str) -> ApiResult<Session> {
    inner
        .session(sid)
        .cloned()
        .ok_or_else(|| ApiError::not_found("session_not_found", "no such session"))
}

/// Create a context and its one page. A session can hold at most `MAX_PAGES_PER_CONTEXT` pages.
async fn new_page(inner: &mut Inner, timeout: Duration) -> ApiResult<Session> {
    let cdp = inner
        .cdp
        .as_mut()
        .expect("ensure_chrome establishes a CDP connection");
    let context = cdp.create_browser_context(timeout).await?;
    let target = cdp
        .create_target("about:blank", Some(&context), timeout)
        .await?;
    let connection = cdp.attach(&target, timeout).await?;
    inner.next_session += 1;
    let pages = 1;
    if !page_fits(pages) {
        // Defensive: the per-context contract is one page per session today. A future change that
        // adds a second page would hit the cap here rather than silently exceeding it.
        let _ = cdp.close_target(&target, Duration::from_secs(2)).await;
        let _ = cdp.dispose_context(&context, Duration::from_secs(2)).await;
        return Err(ApiError::limit("a context cannot hold more than 2 pages"));
    }
    Ok(Session {
        id: format!("s-{}-{:016x}", std::process::id(), random_u64()),
        context,
        target,
        connection,
        pages,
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
                        inner.lifecycle = Lifecycle::Serving;
                        inner.idle_deadline = None;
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
    if let Some(configured) = std::env::var_os("SUMMRISE_CHROME") {
        let candidate = PathBuf::from(configured);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    let allow_system = std::env::var(ALLOW_SYSTEM_ENV).ok().as_deref() == Some("1");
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
    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}/json/version");
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(response) = client.get(&url).send().await {
            if let Ok(bytes) = response.bytes().await {
                if let Ok(body) = serde_json::from_slice::<Value>(&bytes) {
                    if let Some(endpoint) = body
                        .get("webSocketDebuggerUrl")
                        .and_then(Value::as_str)
                        .filter(|value| !value.is_empty())
                    {
                        return Ok(endpoint.to_owned());
                    }
                }
            }
        }
        if Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    Err(ApiError::unavailable(
        "browser_launch_failed",
        "chrome did not open its debugger endpoint in time",
    ))
}

fn validate_url(url: &str) -> ApiResult<()> {
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        Ok(())
    } else {
        Err(ApiError::bad(
            "url_scheme",
            "only http and https URLs are allowed (file:, data:, chrome: and devtools: are refused)",
        ))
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
            "role": node.role,
            "name": node.name,
            "value": node.value,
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
}

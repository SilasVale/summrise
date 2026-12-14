//! The loopback HTTP surface: health, state, and the authorization decision.
//!
//! Health is deliberately unauthenticated and answers even when the token file is missing: a
//! supervisor and a human need one endpoint that says the process is up before anything else can be
//! trusted. Everything that reads device state or asks for a decision requires the install token,
//! compared over bytes in constant time and never logged.

use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::ws::Message;
use axum::extract::{ConnectInfo, Form, Query, RawQuery, State, WebSocketUpgrade};
use axum::http::{header, HeaderMap, Method, StatusCode, Uri};
use axum::middleware;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use summrise_core::txn::WorkSessionId;
use summrise_core::{
    authorize, ApprovalState, Ctx, Decision, DenyReason, Holder, SessionRef, SessionState, Subject,
    ToolCall, Transport, TxnError, TxnId, TxnState, MAX_OPEN_TXNS,
};

use crate::browse::ops_frames;
use crate::capabilities::{self, browser, terminal};
use crate::config::{Config, Release};
use crate::entry;
use crate::files_baseline::Baselines;
use crate::helper;
use crate::panel;
use crate::panel_workspace;
use crate::plugins::host::PluginHost;
use crate::restart;
use crate::store::{Store, EVENT_TAIL};
use crate::watchdog;

mod app_state;
mod enroll_aux;
mod gate;
mod journal_read;
#[cfg(test)]
mod loopback;
mod ops;
mod ops_stream;
mod page_api;
mod panel_audit;
mod panel_aux;
mod panel_bootstrap;
mod panel_browser;
mod panel_call;
mod panel_call_error;
mod panel_facts;
mod panel_files;
mod panel_reads;
mod panel_run;
mod panel_session;
mod panel_terminal;
mod panel_txn;
mod reads;
mod serve;
mod session_api;
mod status_wire;
mod token_file;
mod txn_facts;

use enroll_aux::{enroll_from_panel, enroll_from_panel_form};
use journal_read::journal_read_api;
#[cfg(test)]
pub(crate) use loopback::LOOPBACK_ROUTES;
use ops::{ops_frame, ops_frames_ws};
use ops_stream::{device_console_page_enabled, ops_frames_enabled, ops_stream_enabled};
#[cfg(test)]
use ops_stream::{
    device_console_page_enabled_for, ops_frames_enabled_for, ops_stream_from, OpsStreamMode,
};
use page_api::{authorize_page_api, page_api_binding, page_api_binding_body};
pub(crate) use panel_audit::panel_call_end;
use panel_aux::panel_update;
use panel_bootstrap::{panel_bootstrap_redeem, panel_bootstrap_ticket};
use panel_call::{panel_call_begin, panel_not_audited, publish_panel_call};
use panel_call_error::PanelCallError;
use panel_facts::panel_facts;
use panel_reads::{panel_ops_api, panel_workspace_api};
use panel_run::{panel_run, panel_session_end, panel_txns};
use panel_session::{panel_session_known, work_session_id, PANEL_TXN_ABORT_REASON};
pub use serve::serve;
use status_wire::{
    error_response, sentence_response, unauthorized, AuthorizeRequest, DecisionDto, DegradedHealth,
    Health, HelperRegistration, Status,
};
#[cfg(test)]
use token_file::parse_token_file;
use token_file::{bearer_token, constant_time_eq, decode_hex_32, load_token};
use txn_facts::txn_facts;
pub(crate) mod router;

pub(crate) use app_state::AppState;

use panel_txn::{panel_snapshot, panel_txn_abort};
use reads::read_audit_tail;
use session_api::session_facts;

use panel_terminal::{
    panel_terminal_close, panel_terminal_create, panel_terminal_read, panel_terminal_resize,
    panel_terminal_write,
};

/// The `/mcp` token gate: the same bearer check as the JSON routes, before any MCP handling.
async fn require_install_token(
    State(app): State<AppState>,
    request: axum::extract::Request,
    next: middleware::Next,
) -> Response {
    if !app.authorized(request.headers()) {
        return unauthorized();
    }

    next.run(request).await
}

fn loopback_addr(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, port))
}

async fn bind(config: &Config) -> io::Result<tokio::net::TcpListener> {
    tokio::net::TcpListener::bind(loopback_addr(config.port)).await
}

/// Readiness, not liveness: the answer follows the state document on every probe.
///
/// A process whose `state.json` cannot be read is still alive, but it cannot record a session row,
/// reconcile a swap, or repair anything: to the launcher's probes and the app's own watchdog it must
/// not look healthy. Re-reading is the cheaper correct choice here — one small file per probe, and
/// the answer recovers the moment an operator replaces the document, without a restart or a flag
/// that a successful read would have to remember to clear.
async fn health(State(app): State<AppState>) -> Response {
    // Read the broker before the store: this await is bounded (400 ms for a live broker, 2 s for a
    // cold start) and its failure is data, not an error. The store still decides readiness below.
    let browse = app.browser.broker_health().await;
    match app.store.load() {
        Ok(_) => Json(Health {
            status: "ok",
            version: app.release.version.clone(),
            channel: app.release.channel.clone(),
            pid: std::process::id(),
            txns_working: app.txns.working_count(),
            txns_max: MAX_OPEN_TXNS,
            browse,
        })
        .into_response(),
        Err(error) => {
            eprintln!("summrise-device: /api/health is degraded: {error}");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(DegradedHealth {
                    status: "degraded",
                    reason: format!("state: {error}"),
                }),
            )
                .into_response()
        }
    }
}

/// The document the tray was written against.
///
/// The desktop polls this path every 30 s (`device/desktop-electron/src/main.ts:878`) and hands the
/// raw body to the shell policy's `refreshTrayHealth`, so the shape here is that policy's contract,
/// not this file's taste: `release`, `uptime_secs` and `live_sessions` are read by its committed
/// wasm, and the identity fields `Health` already publishes are kept so one document describes the
/// device. `cpu_pct`/`mem_pct` are deliberately absent: the legacy agent sampled them, this process
/// has no sampler, and a number invented here would be worse than the field the policy keeps.
///
/// Readiness, like `/api/health`: a device that cannot read its state document cannot count its
/// sessions or date its start, and a tray must not print a version from a refusal.
async fn status(State(app): State<AppState>) -> Response {
    match app.store.load() {
        Ok(state) => Json(Status {
            status: "ok",
            version: app.release.version.clone(),
            channel: app.release.channel.clone(),
            pid: std::process::id(),
            release: app.release.version.clone(),
            uptime_secs: uptime_secs(&state.service.started_at),
            live_sessions: state
                .sessions
                .iter()
                .filter(|row| !matches!(row.state, SessionState::Reaped | SessionState::Closed))
                .count(),
            txns_working: app.txns.working_count(),
            txns_max: MAX_OPEN_TXNS,
        })
        .into_response(),
        Err(error) => {
            eprintln!("summrise-device: /api/status is degraded: {error}");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(DegradedHealth {
                    status: "degraded",
                    reason: format!("state: {error}"),
                }),
            )
                .into_response()
        }
    }
}

/// Seconds since `started_at` (the RFC3339 stamp `refresh_start` writes), or `None` when the
/// document's stamp is not a time. `None` keeps the tray's last known uptime; a zero would read as
/// "it just restarted", which is a different claim.
fn uptime_secs(started_at: &str) -> Option<u64> {
    let started = chrono::DateTime::parse_from_rfc3339(started_at)
        .ok()?
        .timestamp_millis();
    let now = chrono::Utc::now().timestamp_millis();
    (now >= started).then(|| ((now - started) / 1000) as u64)
}

/// The header the panel's script sends the token in. A cross-site page cannot set a custom header
/// without a CORS preflight, and this API never grants one.
const PANEL_TOKEN_HEADER: &str = "x-summrise-panel";

/// The AI workspace's optional Session selection and bounded event page.
#[derive(Deserialize)]
struct WorkspaceQuery {
    session: Option<String>,
    limit: Option<u64>,
}

/// 32 bytes from the operating system's generator, as lowercase hex: the same shape the helper's and
/// the console's tokens have, and for the same reason — a token that is guessable is not a token.
fn mint_panel_token() -> String {
    use rand_core::{OsRng, RngCore};

    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    let mut text = String::with_capacity(64);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }

    text
}

/// `GET /api/terminal`: the live terminal sessions, read-only, for the panel's list.
async fn panel_terminal(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Response, gate::PanelRefusal> {
    gate::panel_read_gate(&app, peer, &headers)?;
    let sessions: Vec<serde_json::Value> = app
        .terminal
        .list()
        .into_iter()
        .map(|session| {
            serde_json::json!({
                "id": session.id.as_str(),
                "kind": session.kind.as_str(),
                "shell": session.shell,
                "started_at_ms": session.started_at_ms,
                "holder": terminal::holder_json(&session.holder),
                "goal": session.goal.as_ref().map(terminal::goal_json),
            })
        })
        .collect();
    Ok(Json(serde_json::json!({ "sessions": sessions })).into_response())
}

#[derive(Deserialize)]
struct PanelTerminalCreate {
    kind: String,
    port: Option<String>,
    baud: Option<u32>,
    shell: Option<String>,
}

#[derive(Deserialize)]
struct PanelTerminalResize {
    rows: u16,
    cols: u16,
}

#[derive(Deserialize)]
struct PanelTerminalWrite {
    data: String,
}

#[derive(Deserialize)]
struct PanelTerminalRead {
    cursor: Option<u64>,
    /// How long the read may park waiting for output. The panel asks for 15 s; the device caps it.
    wait_ms: Option<u64>,
}

/// The one gate every panel terminal operation passes: a loopback peer and this boot's panel
/// token, or a verified C1 principal bound to this request (see
/// [`AppState::panel_principal_admitted`]).
fn panel_terminal_allowed(
    app: &AppState,
    peer: SocketAddr,
    headers: &HeaderMap,
    request: &crate::principal::RequestBinding<'_>,
) -> bool {
    peer.ip().is_loopback() && app.panel_authorized_or_principal(headers, request)
}

// Per-request, positive test checkpoints; production builds contain neither hooks nor waits.
#[cfg(all(test, unix))]
#[derive(Clone, Debug)]
struct PanelTestEvent {
    tool: &'static str,
    stage: &'static str,
    txn: Option<TxnId>,
    receipt: Option<serde_json::Value>,
}

#[cfg(all(test, unix))]
struct PanelTestControl {
    events: tokio::sync::mpsc::UnboundedSender<PanelTestEvent>,
    gates: std::collections::HashMap<(&'static str, &'static str), Arc<tokio::sync::Semaphore>>,
}

// Weak capture observes the constructor's actual service, without adding a product API or DTO.
// Shared by the Unix-only panel-call tests and the cross-platform panel browser-api tests.
#[cfg(test)]
thread_local! {
    static PANEL_TEST_TERMINAL: std::cell::RefCell<Option<std::sync::Weak<terminal::PtyRegistry>>> =
        const { std::cell::RefCell::new(None) };
    // The single-Overview page no longer prints `data-boot`; the cursor contract still needs this
    // boot to be asserted by the route tests. Capture the router's own id without a product DTO.
    static PANEL_TEST_BOOT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(all(test, unix))]
tokio::task_local! {
    static PANEL_TEST_CONTROL: Arc<PanelTestControl>;
}

#[cfg(all(test, unix))]
async fn panel_test_checkpoint(
    call: &PanelCall<'_>,
    stage: &'static str,
    receipt: Option<serde_json::Value>,
) {
    if let Ok(control) = PANEL_TEST_CONTROL.try_with(Arc::clone) {
        let _ = control.events.send(PanelTestEvent {
            tool: call.tool,
            stage,
            txn: call.txn.clone(),
            receipt,
        });
        if let Some(gate) = control.gates.get(&(call.tool, stage)) {
            if let Ok(permit) = gate.acquire().await {
                permit.forget();
            }
        }
    }
}

/// One panel operation in flight: the audit's call id, the `trace.call` its journal pair shares,
/// and the tool it is running.
///
/// The three travel together because every ending names all three: the audit's `end` line, the
/// journal's `call.finished`/`call.denied`, and the trace a reader joins them by. The id is the
/// audit's own counter, so one call has one id in both records.
pub(crate) struct PanelCall<'a> {
    id: u64,
    trace: String,
    tool: &'static str,
    txn: Option<TxnId>,
    owns_txn: bool,
    app: &'a AppState,
    /// Consumed once, while the trace's transaction id remains available to audit and publication.
    reserved: bool,
    started: bool,
    /// Capture the actual dispatch result before the first ending await; None remains unknown.
    outcome: Option<bool>,
}

impl PanelCall<'_> {
    fn release(&mut self, reason: Option<&'static str>) -> Option<crate::txns::Receipt> {
        if !std::mem::take(&mut self.reserved) {
            return None;
        }
        self.app.txns.finish_panel(
            &self.app.terminal,
            self.txn
                .as_ref()
                .expect("a reservation carries its resolved transaction"),
            self.owns_txn,
            reason,
            now_ms(),
        )
    }
}

impl Drop for PanelCall<'_> {
    fn drop(&mut self) {
        if self.reserved {
            if !self.started {
                if let Some(txn) = &self.txn {
                    self.app.txns.touch(txn, now_ms());
                    self.app.txns.record_refusal(txn);
                }
            }
            // Known success stays successful if the audit ending is cancelled. Unknown execution
            // is an aborted panel declaration, never an invented dispatch failure or finished row.
            let reason = match self.outcome {
                Some(true) => None,
                Some(false) => Some("the panel operation failed"),
                None => Some("the panel request was cancelled before its outcome was known"),
            };
            let _ = self.release(reason);
        }
    }
}

async fn current_state(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if !app.authorized(&headers) {
        return unauthorized();
    }

    match app.store.load() {
        Ok(state) => Json(state).into_response(),
        Err(error) => {
            // The path and the parse failure are diagnostic; the token is not in either.
            eprintln!("summrise-device: GET /api/state could not read the document: {error}");
            error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "state_unavailable",
                Some(error.to_string()),
            )
        }
    }
}

async fn authorize_request(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AuthorizeRequest>,
) -> Response {
    if !app.authorized(&headers) {
        return unauthorized();
    }

    // The body names a tool and nothing else (fix design F7). The subject is the install token's
    // owner, the transport is the authenticated loopback channel, `destructive` is the device's table,
    // and the clock is the device's: none of those are expressible on the wire, so a caller cannot
    // assert `owner`, downgrade `destructive`, or move the clock to revive an expired grant.
    let Some(destructive) = capabilities::destructive(&request.tool) else {
        return Json(DecisionDto::from(Decision::Deny {
            reason: DenyReason::DefaultDeny,
        }))
        .into_response();
    };

    let context = Ctx {
        subject: Subject::Owner,
        grant: None,
        transport: Transport::Loopback,
        approval: ApprovalState::NotRequired,
        now_ms: now_ms(),
    };
    let tool = ToolCall::new(request.tool, destructive);

    Json(DecisionDto::from(authorize(&context, &tool))).into_response()
}

/// The device's clock, in Unix milliseconds: the only clock a decision uses.
pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

async fn register_helper(State(app): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let Some(helper) = app.helper.as_ref() else {
        return error_response(StatusCode::NOT_FOUND, "no helper", None);
    };
    if !helper.authorized(&headers) {
        return unauthorized();
    }
    let Ok(registration) = serde_json::from_slice::<HelperRegistration>(&body) else {
        return error_response(StatusCode::BAD_REQUEST, "bad registration", None);
    };
    helper.registered(registration.port, registration.pid);
    StatusCode::NO_CONTENT.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::http::panel_call::panel_transaction;
    use crate::http::panel_reads::panel_ops_query;
    use crate::http::reads::read_audit_tail;

    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Mutex;

    use axum::body::Body;
    use axum::http::{header, Request};
    use serde_json::{json, Value};
    use tower::ServiceExt;

    use summrise_core::{Decision, DenyReason, SessionKind, SessionRow, SessionState};
    use summrise_release::Channel;

    use crate::test_support::TempDir;

    const TOKEN: [u8; 32] = [0x5a; 32];

    pub(crate) fn token_hex() -> String {
        TOKEN.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    pub(crate) struct Fixture {
        /// Kept alive so the config's paths exist for the whole test.
        pub(crate) _dir: TempDir,
        pub(crate) config: Config,
        pub(crate) store: Store,
    }

    pub(crate) fn fixture(label: &str, token_file: Option<&str>) -> Fixture {
        fixture_with_release(label, token_file, None, None, None)
    }

    pub(crate) fn fixture_with_release(
        label: &str,
        token_file: Option<&str>,
        release_version: Option<&str>,
        release_sha: Option<&str>,
        release_channel: Option<Channel>,
    ) -> Fixture {
        let dir = TempDir::new(label);
        let install = dir.join("install");
        let data = dir.join("data");
        fs::create_dir_all(&install).expect("the install directory is creatable");
        fs::create_dir_all(&data).expect("the data directory is creatable");

        let token_path = dir.join("token");
        if let Some(contents) = token_file {
            fs::write(&token_path, contents).expect("the token fixture is written");
        }
        // A real directory under the fixture: a capability built from this config must be able to
        // root itself here, so the test does not hide a path a later task would resolve.
        let files_root = dir.join("workspace");
        fs::create_dir_all(&files_root).expect("the files root is creatable");

        let config = Config {
            install,
            data,
            port: 0,
            token_file: token_path,
            files_root,
            files_shared_root: None,
            release_version: release_version.map(str::to_owned),
            release_sha: release_sha.map(str::to_owned),
            release_channel,
            supervised: release_sha.is_some(),
            console_url: None,
            console_token_file: None,
            console_allow_plaintext: false,
            mesh_broker: None,
            mesh_relay: None,
            mesh_stun: None,
            mesh_broker_pin: None,
            mesh_broker_pin_next: None,
            mesh_broker_allow_insecure: false,
            entry: crate::entry::EntryConfig::default(),
        };
        let store = Store::new(&config.install, &config.data, config.release());
        Fixture {
            _dir: dir,
            config,
            store,
        }
    }

    impl Fixture {
        pub(crate) fn app(&self) -> Router {
            self.app_with(None, restart::none())
        }

        /// The same router with an event journal attached, for the tests that read its pair back.
        fn app_with_bus(&self, bus: Option<Arc<summrise_bus::Bus>>) -> Router {
            router::router_with(
                &self.config,
                self.store.clone(),
                terminal::Limits::default(),
                None,
                None,
                None,
                restart::none(),
                Arc::new(PluginHost::load(&self.config.data)),
                None,
                bus,
                "test",
            )
            .0
        }

        /// The router and the transaction registry it shares with its MCP service, for the test
        /// that reads a panel transaction's record after the page's calls.
        fn app_and_txns(&self) -> (Router, Arc<crate::txns::TxnRegistry>) {
            let (app, _browser, txns, _runs) = router::router_with(
                &self.config,
                self.store.clone(),
                terminal::Limits::default(),
                None,
                None,
                None,
                restart::none(),
                Arc::new(PluginHost::load(&self.config.data)),
                None,
                None,
                "test",
            );
            (app, txns)
        }

        /// The same router with an explicit Browser registry. The returned Arc proves which registry
        /// the panel received; production `router_with` always takes its ordinary no-override path.
        pub(crate) fn app_and_txns_with_browser(
            &self,
            browser: Arc<browser::BrowserRegistry>,
        ) -> (
            Router,
            Arc<browser::BrowserRegistry>,
            Arc<crate::txns::TxnRegistry>,
            Arc<capabilities::runs::Runs>,
        ) {
            router::router_with_browser(
                &self.config,
                self.store.clone(),
                terminal::Limits::default(),
                None,
                None,
                None,
                restart::none(),
                Arc::new(PluginHost::load(&self.config.data)),
                None,
                None,
                "test",
                Some(browser),
                None,
                None,
            )
        }

        /// The same router with pinned console-auth facts, for the C3 panel-principal tests:
        /// a test root key and the C1 flag on, so a credential signed by that root verifies.
        fn app_with_console_auth(&self, auth: crate::ops_console::ConsoleAuth) -> Router {
            router::router_with_browser(
                &self.config,
                self.store.clone(),
                terminal::Limits::default(),
                None,
                None,
                None,
                restart::none(),
                Arc::new(PluginHost::load(&self.config.data)),
                None,
                None,
                "test",
                None,
                None,
                Some(auth),
            )
            .0
        }

        /// The same router with a helper identity, for the registration test.
        fn app_with_helper(&self, helper: Arc<crate::helper::Helper>) -> Router {
            self.app_with(Some(helper), restart::none())
        }

        /// The same router with a recorded restart hook, for the supervised-enrolment test.
        fn app_with_restart(&self, restart: crate::restart::Hook) -> Router {
            self.app_with(None, restart)
        }

        /// The one place the router arguments are listed; a new dependency is one edit.
        fn app_with(
            &self,
            helper: Option<Arc<crate::helper::Helper>>,
            restart: crate::restart::Hook,
        ) -> Router {
            router::router_with(
                &self.config,
                self.store.clone(),
                terminal::Limits::default(),
                None,
                None,
                helper,
                restart,
                Arc::new(PluginHost::load(&self.config.data)),
                None,
                None,
                "test",
            )
            .0
        }

        fn saved_state(&self) -> summrise_core::State {
            let mut state = self.store.initial();
            state.sessions = vec![SessionRow {
                id: "session-1".to_owned(),
                kind: SessionKind::Pty,
                state: SessionState::Attached,
            }];
            self.store.save(&state).expect("the state saves");
            state
        }
    }

    #[cfg(unix)]
    mod panel_calls {
        use super::*;
        use crate::http::panel_bootstrap::{
            panel_bootstrap_redeem, panel_bootstrap_ticket, BootstrapRedeemBody,
        };
        use summrise_core::{HolderKind, MAX_OPEN_TXNS};
        use tokio::sync::{mpsc, Semaphore};

        const DEADLINE: Duration = Duration::from_secs(10);

        struct RouteFixture {
            app: Router,
            txns: Arc<crate::txns::TxnRegistry>,
            terminal: Arc<terminal::PtyRegistry>,
            token: String,
            fixture: Fixture,
        }

        fn peer(mut request: Request<Body>) -> Request<Body> {
            request
                .extensions_mut()
                .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 23456))));
            request
        }

        impl RouteFixture {
            async fn new(label: &str) -> Self {
                let fixture = fixture(label, None);
                fixture.store.save(&fixture.store.initial()).unwrap();
                let (app, txns) = fixture.app_and_txns();
                let terminal = PANEL_TEST_TERMINAL
                    .with(|slot| {
                        slot.borrow_mut()
                            .take()
                            .and_then(|terminal| terminal.upgrade())
                    })
                    .expect("the actual router retains its real terminal service");
                let token = boot_token(app.clone()).await;
                Self {
                    app,
                    txns,
                    terminal,
                    token,
                    fixture,
                }
            }

            fn request(&self, method: &str, path: &str, body: Option<Value>) -> Request<Body> {
                let mut request = Request::builder()
                    .method(method)
                    .uri(path)
                    .header("x-summrise-panel", &self.token);
                let payload = if let Some(body) = body {
                    request = request.header(header::CONTENT_TYPE, "application/json");
                    Body::from(body.to_string())
                } else {
                    Body::empty()
                };
                peer(request.body(payload).unwrap())
            }

            async fn open(&self) -> String {
                let (status, value) = send(
                    self.app.clone(),
                    self.request(
                        "POST",
                        "/api/terminal/create",
                        Some(json!({"kind":"pty","shell":"/bin/cat"})),
                    ),
                )
                .await;
                assert_eq!(status, StatusCode::OK, "{value}");
                value["id"].as_str().unwrap().to_owned()
            }

            fn audit(&self) -> Vec<Value> {
                fs::read_to_string(self.fixture.config.data.join("events.jsonl"))
                    .unwrap_or_default()
                    .lines()
                    .map(|line| serde_json::from_str(line).unwrap())
                    .collect()
            }

            fn working(&self, purpose: &str, session: Option<&str>) -> TxnId {
                self.txns
                    .begin(
                        Holder::install(),
                        purpose,
                        session.map(SessionRef::new),
                        None,
                        now_ms(),
                    )
                    .expect("the fixture has capacity")
                    .id()
                    .clone()
            }

            /// An `AppState` sharing this fixture's registry, so `txn_facts` can be read directly.
            fn app_state(&self) -> AppState {
                AppState {
                    token: None,
                    store: self.fixture.store.clone(),
                    release: self.fixture.config.release(),
                    helper: None,
                    data: self.fixture.config.data.clone(),
                    files_root: self.fixture.config.files_root.clone(),
                    port: 0,
                    panel_token: self.token.clone(),
                    bootstrap_tickets: Arc::new(std::sync::Mutex::new(
                        std::collections::HashMap::new(),
                    )),
                    boot: 1,
                    audit: Arc::new(crate::mcp::Audit::new(&self.fixture.config.data)),
                    supervised: false,
                    restart: restart::none(),
                    terminal: self.terminal.clone(),
                    browser: Arc::new(browser::BrowserRegistry::new(
                        &self.fixture.config.data,
                        &self.fixture.config.install,
                    )),
                    txns: self.txns.clone(),
                    baselines: Arc::new(Baselines::new()),
                    bus: None,
                    console_auth: crate::ops_console::ConsoleAuth::default(),
                }
            }
        }

        /// The bootstrap route is wired on the real router: loopback peer + allowlisted Host
        /// mints through HTTP, not only through the handler directly.
        #[tokio::test]
        async fn bootstrap_route_mints_over_the_router_for_loopback_allowlisted_host() {
            let fixture = RouteFixture::new("panel-bootstrap-route").await;
            let request = Request::builder()
                .method("GET")
                .uri("/api/panel/bootstrap")
                .header("host", "127.0.0.1:7737")
                .body(Body::empty())
                .unwrap();
            let (status, value) = send(fixture.app.clone(), peer(request)).await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(value["local"], Value::Bool(true));
            assert!(value["ticket"].as_str().is_some_and(|t| !t.is_empty()));
        }

        /// S0/B5 bootstrap rejection matrix: only loopback + allowlisted Host mints, a ticket
        /// redeems exactly once, and expired/replayed/unknown tickets are indistinguishable.
        #[tokio::test]
        async fn bootstrap_ticket_matrix_refuses_remote_wrong_host_missing_host_replay_and_expiry()
        {
            let fixture = RouteFixture::new("panel-bootstrap-s0").await;
            let state = fixture.app_state();
            let loopback = SocketAddr::from(([127, 0, 0, 1], 23456));
            let remote = SocketAddr::from(([198, 51, 100, 7], 23456));
            let host = |value: &str| {
                let mut headers = HeaderMap::new();
                headers.insert(header::HOST, value.parse().unwrap());
                headers
            };
            let good_host = host("127.0.0.1:7737");

            // Wrong Host is refused before any ticket exists.
            let response = panel_bootstrap_ticket(
                State(state.clone()),
                ConnectInfo(loopback),
                host("evil.example:7737"),
            )
            .await;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            // A non-loopback peer is refused even with an allowlisted Host.
            let response = panel_bootstrap_ticket(
                State(state.clone()),
                ConnectInfo(remote),
                good_host.clone(),
            )
            .await;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            // A missing Host fails closed.
            let response = panel_bootstrap_ticket(
                State(state.clone()),
                ConnectInfo(loopback),
                HeaderMap::new(),
            )
            .await;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            assert!(state.bootstrap_tickets.lock().unwrap().is_empty());

            // Happy path: mint over loopback + allowlisted Host.
            let response = panel_bootstrap_ticket(
                State(state.clone()),
                ConnectInfo(loopback),
                good_host.clone(),
            )
            .await;
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            let minted: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(minted["local"], Value::Bool(true));
            let ticket = minted["ticket"].as_str().unwrap().to_owned();

            // Redeem under a wrong Host is refused and does not consume the ticket.
            let response = panel_bootstrap_redeem(
                State(state.clone()),
                ConnectInfo(loopback),
                host("evil.example:7737"),
                Json(BootstrapRedeemBody {
                    ticket: ticket.clone(),
                }),
            )
            .await;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);

            // Redeem once over loopback: the panel token, and only here.
            let response = panel_bootstrap_redeem(
                State(state.clone()),
                ConnectInfo(loopback),
                good_host.clone(),
                Json(BootstrapRedeemBody {
                    ticket: ticket.clone(),
                }),
            )
            .await;
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            let redeemed: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(redeemed["panel_token"].as_str().unwrap(), fixture.token);

            // Replay of the consumed ticket is refused.
            let response = panel_bootstrap_redeem(
                State(state.clone()),
                ConnectInfo(loopback),
                good_host.clone(),
                Json(BootstrapRedeemBody { ticket }),
            )
            .await;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);

            // An expired ticket (inserted already past its TTL) is refused the same way.
            state
                .bootstrap_tickets
                .lock()
                .unwrap()
                .insert("expired-ticket".to_owned(), 1);
            let response = panel_bootstrap_redeem(
                State(state.clone()),
                ConnectInfo(loopback),
                good_host,
                Json(BootstrapRedeemBody {
                    ticket: "expired-ticket".to_owned(),
                }),
            )
            .await;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
        }

        #[tokio::test]
        async fn panel_txns_lists_every_working_record_and_refuses_remote_peers() {
            let fixture = RouteFixture::new("panel-txns-working").await;
            let first = fixture.working("private panel purpose", Some("session-1"));
            let second = fixture.working("machine work", None);
            let before = fixture.audit().len();

            let (status, value) = send(
                fixture.app.clone(),
                fixture.request("GET", "/api/panel/txns", None),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(value["txns_working"], 2);
            assert_eq!(value["txns_max"], MAX_OPEN_TXNS);
            let listed = value["txns"].as_array().expect("a working list");
            assert_eq!(
                listed.len(),
                2,
                "the registry, not the audit tail, supplies the list: {value}"
            );
            let session_txn = listed
                .iter()
                .find(|fact| fact["id"] == first.as_str())
                .expect("the session-bound working record is listed");
            assert_eq!(session_txn["state"], "working");
            assert_eq!(session_txn["purpose"], "private panel purpose");
            assert_eq!(session_txn["session"], "session-1");
            assert_eq!(session_txn["retained"], true);
            assert!(listed.iter().any(|fact| fact["id"] == second.as_str()));
            assert_eq!(fixture.audit().len(), before, "a read writes no audit");

            let mut remote = get("/api/panel/txns", None);
            remote
                .extensions_mut()
                .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 10], 23_456))));
            let (status, value) = send(fixture.app.clone(), remote).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert_eq!(value["error"], "loopback_only");

            // Loopback is not enough: the read carries operator detail, so it needs the
            // panel token like the other panel routes.
            let (status, value) =
                send(fixture.app.clone(), peer(get("/api/panel/txns", None))).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert_eq!(value["error"], "unauthorized");
        }

        #[tokio::test]
        async fn panel_txns_includes_a_working_record_whose_begin_row_is_not_retained() {
            let fixture = RouteFixture::new("panel-txns-no-begin").await;
            let id = fixture.working("survives audit rotation", None);
            fs::write(
                fixture.fixture.config.data.join("events.jsonl"),
                format!(
                    "{}\n",
                    json!({"id": 7, "ts_ms": now_ms() as u64, "event": "begin", "tool": "host.facts", "decision": "allow", "transport": "panel"})
                ),
            )
            .expect("an unrelated bounded audit tail is written");

            let (status, value) = send(
                fixture.app.clone(),
                fixture.request("GET", "/api/panel/txns", None),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert!(
                value["txns"]
                    .as_array()
                    .expect("a working list")
                    .iter()
                    .any(|fact| {
                        fact["id"] == id.as_str()
                            && fact["purpose"] == "survives audit rotation"
                            && fact["state"] == "working"
                            && fact["retained"] == true
                    }),
                "the working record is seeded from the registry even without txn.begin: {value}"
            );
        }

        #[tokio::test]
        async fn panel_snapshot_needs_the_panel_token_and_refuses_remote_peers() {
            let fixture = RouteFixture::new("panel-snapshot-token").await;

            let (status, value) = send(fixture.app.clone(), peer(get("/api/panel", None))).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert_eq!(value["error"], "unauthorized");

            let mut remote = get("/api/panel", None);
            remote
                .extensions_mut()
                .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 10], 23_456))));
            let (status, value) = send(fixture.app.clone(), remote).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert_eq!(value["error"], "loopback_only");

            let (status, value) = send(
                fixture.app.clone(),
                fixture.request("GET", "/api/panel", None),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert!(value["version"].is_string(), "{value}");
            assert!(value["state"].is_object(), "{value}");
        }

        #[tokio::test]
        async fn panel_terminal_needs_the_panel_token_and_refuses_remote_peers() {
            let fixture = RouteFixture::new("panel-terminal-token").await;

            let (status, value) = send(fixture.app.clone(), peer(get("/api/terminal", None))).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert_eq!(value["error"], "unauthorized");

            // A wrong 64-hex token is refused exactly like an absent one.
            let wrong = Request::builder()
                .method("GET")
                .uri("/api/terminal")
                .header(PANEL_TOKEN_HEADER, "0".repeat(64))
                .body(Body::empty())
                .expect("the request builds");
            let (status, value) = send(fixture.app.clone(), peer(wrong)).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert_eq!(value["error"], "unauthorized");

            let mut remote = get("/api/terminal", None);
            remote
                .extensions_mut()
                .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 10], 23_456))));
            let (status, value) = send(fixture.app.clone(), remote).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert_eq!(value["error"], "loopback_only");

            let (status, value) = send(
                fixture.app.clone(),
                fixture.request("GET", "/api/terminal", None),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert!(value["sessions"].is_array(), "{value}");
        }

        fn abort_form_with(id: &TxnId, panel_token: Option<&str>, confirm: bool) -> Request<Body> {
            let mut request = Request::builder()
                .method("POST")
                .uri(format!("/api/panel/txns/{id}/abort"))
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
            if let Some(token) = panel_token {
                request = request.header(PANEL_TOKEN_HEADER, token);
            }
            let token = panel_token.unwrap_or_default();
            let body = if confirm {
                format!("panel_token={token}&confirm=yes")
            } else {
                format!("panel_token={token}")
            };
            peer(
                request
                    .body(Body::from(body))
                    .expect("the abort request builds"),
            )
        }

        fn abort_form(id: &TxnId, panel_token: Option<&str>) -> Request<Body> {
            abort_form_with(id, panel_token, false)
        }

        /// The first press is a question, not the ending: a page that names what would end, asks
        /// for the explicit yes and keeps the way back.
        fn assert_abort_confirm_page(html: &str, id: &TxnId, token: &str) {
            assert!(html.starts_with("<!DOCTYPE html>"), "{html}");
            assert!(html.contains("Abort this transaction?"), "{html}");
            assert!(
                html.contains(&format!(r#"action="/api/panel/txns/{id}/abort""#)),
                "{html}"
            );
            assert!(html.contains(r#"name="confirm" value="yes""#), "{html}");
            assert!(
                html.contains(&format!(r#"name="panel_token" value="{token}""#)),
                "the confirmation form carries the token that authorized the ask: {html}"
            );
            assert!(html.contains(r#"href="/console-app#activity""#), "{html}");
        }

        #[tokio::test]
        async fn panel_txn_abort_rejects_missing_wrong_and_remote_authorization_without_changes() {
            let fixture = RouteFixture::new("panel-txn-abort-denied").await;
            let id = fixture.working("keep working", None);
            let before = fixture.audit().len();
            let wrong = "0".repeat(64);
            for token in [None, Some(wrong.as_str())] {
                let (status, html) = send_raw(fixture.app.clone(), abort_form(&id, token)).await;
                assert_eq!(status, StatusCode::FORBIDDEN, "{html}");
                assert!(html.contains("This panel is not authorized"), "{html}");
                assert!(
                    html.contains(r#"href="/console-app#activity""#),
                    "the refusal keeps a way back: {html}"
                );
                assert!(
                    !html.contains(r#""error""#),
                    "the browser never sees the JSON error body: {html}"
                );
                assert_eq!(
                    fixture.txns.get(&id).expect("the record remains").state(),
                    TxnState::Working
                );
                assert_eq!(
                    fixture.audit().len(),
                    before,
                    "a denied abort writes no audit"
                );
            }

            let mut remote = abort_form(&id, Some(&fixture.token));
            remote
                .extensions_mut()
                .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 11], 23_456))));
            let (status, value) = send(fixture.app.clone(), remote).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert_eq!(value["error"], "loopback_only");
            assert_eq!(
                fixture.txns.get(&id).expect("the record remains").state(),
                TxnState::Working
            );
            assert_eq!(
                fixture.audit().len(),
                before,
                "a remote abort writes no audit"
            );
        }

        #[tokio::test]
        async fn panel_txn_abort_asks_before_it_ends_and_answers_a_page() {
            let fixture = RouteFixture::new("panel-txn-abort-ok").await;
            let id = fixture.working("recover this work", None);
            let before = fixture.audit().len();

            let mut ask = abort_form(&id, Some(&fixture.token));
            ask.headers_mut().remove(PANEL_TOKEN_HEADER);
            let (status, html) = send_raw(fixture.app.clone(), ask).await;
            assert_eq!(status, StatusCode::OK, "{html}");
            assert_abort_confirm_page(&html, &id, &fixture.token);
            assert!(
                html.contains("recover this work"),
                "the question names what would end: {html}"
            );
            assert_eq!(
                fixture.txns.get(&id).expect("the record remains").state(),
                TxnState::Working,
                "the ask ends nothing"
            );
            assert_eq!(fixture.audit().len(), before, "the ask writes no audit");

            let mut confirm = abort_form_with(&id, Some(&fixture.token), true);
            confirm.headers_mut().remove(PANEL_TOKEN_HEADER);
            let (status, html) = send_raw(fixture.app.clone(), confirm).await;
            assert_eq!(status, StatusCode::OK, "{html}");
            assert!(html.starts_with("<!DOCTYPE html>"), "{html}");
            assert!(html.contains("Transaction aborted"), "{html}");
            assert!(html.contains(id.as_str()), "{html}");
            assert!(html.contains("ended from the device panel"), "{html}");
            assert!(html.contains(r#"href="/console-app#activity""#), "{html}");
            assert!(
                !html.contains(r#""state":"aborted""#),
                "never the raw receipt: {html}"
            );
            let record = fixture.txns.get(&id).expect("the receipt is retained");
            assert_eq!(record.state(), TxnState::Aborted);
            assert_eq!(fixture.txns.working_count(), 0);

            let rows = &fixture.audit()[before..];
            assert_eq!(rows.len(), 2, "one authorization pair: {rows:?}");
            assert_eq!(rows[0]["event"], "begin");
            assert_eq!(rows[0]["tool"], "txn.abort");
            assert_eq!(rows[0]["decision"], "allow");
            assert_eq!(rows[0]["transport"], "panel");
            assert_eq!(rows[0]["txn"], id.as_str());
            assert_eq!(rows[1]["event"], "end");
            assert_eq!(rows[1]["id"], rows[0]["id"]);
            assert_eq!(rows[1]["ok"], true);
            assert_eq!(rows[1]["outcome"], "aborted");
            assert_eq!(rows[1]["txn"], id.as_str());
        }

        #[tokio::test]
        async fn panel_txn_abort_accepts_the_panel_header_without_a_form_body() {
            let fixture = RouteFixture::new("panel-txn-abort-header").await;
            let id = fixture.working("header authorized work", None);
            let request = Request::builder()
                .method("POST")
                .uri(format!("/api/panel/txns/{id}/abort"))
                .header(PANEL_TOKEN_HEADER, &fixture.token)
                .body(Body::empty())
                .expect("the header-only abort request builds");

            let (status, html) = send_raw(fixture.app.clone(), peer(request)).await;
            assert_eq!(status, StatusCode::OK, "{html}");
            assert_abort_confirm_page(&html, &id, &fixture.token);
            assert_eq!(fixture.txns.working_count(), 1, "the ask ends nothing");

            let (status, html) = send_raw(
                fixture.app.clone(),
                abort_form_with(&id, Some(&fixture.token), true),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{html}");
            assert_eq!(fixture.txns.working_count(), 0);
        }

        #[tokio::test]
        async fn panel_txn_abort_refuses_unknown_and_ended_ids_without_a_receipt() {
            let fixture = RouteFixture::new("panel-txn-abort-absence").await;
            let ended = fixture.working("already finished", None);
            fixture
                .txns
                .end(
                    &ended,
                    &Holder::install(),
                    TxnState::Committed,
                    None,
                    None,
                    now_ms(),
                )
                .expect("the author ends the record");
            let before = fixture.audit().len();

            for (id, expected_status, expected_sentence) in [
                (
                    TxnId::new("txn-missing"),
                    StatusCode::NOT_FOUND,
                    "No transaction with this id is recorded on this machine.",
                ),
                (
                    ended,
                    StatusCode::CONFLICT,
                    "It is no longer working, so there is nothing to abort.",
                ),
            ] {
                let (status, html) =
                    send_raw(fixture.app.clone(), abort_form(&id, Some(&fixture.token))).await;
                assert_eq!(status, expected_status, "{html}");
                assert!(html.starts_with("<!DOCTYPE html>"), "{html}");
                assert!(html.contains(expected_sentence), "{html}");
                assert!(html.contains(r#"href="/console-app#activity""#), "{html}");
                assert_eq!(
                    fixture.audit().len(),
                    before,
                    "an absent target writes no abort audit"
                );
            }
        }

        #[tokio::test]
        async fn panel_session_end_requires_panel_token_and_loopback_without_mutation() {
            let fixture = RouteFixture::new("panel-session-end-auth").await;
            let id = fixture.working("must remain working", Some("session-a"));
            let before = fixture.audit().len();
            let path = "/api/panel/session/session-a/end".to_owned();

            let missing = Request::builder()
                .method("POST")
                .uri(&path)
                .body(Body::empty())
                .unwrap();
            let (status, value) = send(fixture.app.clone(), peer(missing)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{value}");
            assert_eq!(value["error"], "panel_only");

            let mut remote = fixture.request("POST", &path, None);
            remote
                .extensions_mut()
                .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 10], 23_456))));
            let (status, value) = send(fixture.app.clone(), remote).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{value}");
            assert_eq!(value["error"], "panel_only");
            assert_eq!(
                fixture.txns.get(&id).expect("record remains").state(),
                TxnState::Working
            );
            assert_eq!(fixture.audit().len(), before);
        }

        #[tokio::test]
        async fn panel_session_end_distinguishes_unknown_and_no_working_session() {
            let fixture = RouteFixture::new("panel-session-end-absence").await;
            let (status, value) = send(
                fixture.app.clone(),
                fixture.request("POST", "/api/panel/session/session-missing/end", None),
            )
            .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{value}");
            assert_eq!(value["error"], "unknown_session");

            let live = fixture.open().await;
            let before = fixture.audit().len();
            let (status, value) = send(
                fixture.app.clone(),
                fixture.request("POST", &format!("/api/panel/session/{live}/end"), None),
            )
            .await;
            assert_eq!(status, StatusCode::CONFLICT, "{value}");
            assert_eq!(value["error"], "no_working_session");
            assert_eq!(
                fixture.audit().len(),
                before,
                "refused endings write no commit audit"
            );
        }

        #[tokio::test]
        async fn panel_session_end_commits_once_returns_receipt_and_keeps_terminal_live() {
            let fixture = RouteFixture::new("panel-session-end-commit").await;
            let session = fixture.open().await;
            let id = fixture.working("finish the recorded work", Some(&session));
            let before = fixture.audit().len();
            let (status, value) = send(
                fixture.app.clone(),
                fixture.request("POST", &format!("/api/panel/session/{session}/end"), None),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(value["txn"], id.as_str());
            assert_eq!(value["state"], "committed");
            assert_eq!(
                fixture.txns.get(&id).expect("receipt retained").state(),
                TxnState::Committed
            );
            assert_eq!(fixture.txns.working_on(&SessionRef::new(&session)), None);
            let audit = fixture.audit();
            let rows = &audit[before..];
            assert_eq!(rows.len(), 2, "{rows:?}");
            assert_eq!(rows[0]["tool"], "txn.commit");
            assert_eq!(rows[0]["event"], "begin");
            assert_eq!(rows[1]["event"], "end");
            assert_eq!(rows[1]["outcome"], "committed");

            let (status, value) = send(
                fixture.app.clone(),
                fixture.request("GET", "/api/terminal", None),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert!(value["sessions"]
                .as_array()
                .expect("sessions")
                .iter()
                .any(|entry| entry["id"] == session.as_str()));
            let after = fixture.audit().len();
            let (status, value) = send(
                fixture.app.clone(),
                fixture.request("POST", &format!("/api/panel/session/{session}/end"), None),
            )
            .await;
            assert_eq!(status, StatusCode::CONFLICT, "{value}");
            assert_eq!(value["error"], "no_working_session");
            assert_eq!(
                fixture.audit().len(),
                after,
                "a second End cannot commit twice"
            );
        }

        #[tokio::test]
        async fn panel_session_end_refuses_before_commit_when_audit_is_unwritable() {
            let fixture = RouteFixture::new("panel-session-end-audit").await;
            let id = fixture.working("must remain working", Some("session-a"));
            let path = fixture.fixture.config.data.join("events.jsonl");
            fs::write(&path, "").expect("audit starts writable");
            let backup = fixture
                .fixture
                .config
                .data
                .join("events.before-session-end");
            fs::rename(&path, &backup).expect("audit moves aside");
            fs::create_dir(&path).expect("audit path is occupied");

            let (status, value) = send(
                fixture.app.clone(),
                fixture.request("POST", "/api/panel/session/session-a/end", None),
            )
            .await;
            assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{value}");
            assert_eq!(value["error"], "audit_unwritable");
            assert_eq!(
                fixture.txns.get(&id).expect("record remains").state(),
                TxnState::Working
            );
        }

        #[tokio::test]
        async fn txn_facts_carry_work_session_only_for_live_records() {
            let fixture = RouteFixture::new("panel-t3-txn-facts").await;
            let txn_id = fixture.working("browser-only work", None);
            let work = fixture
                .txns
                .get(&txn_id)
                .unwrap()
                .work_session()
                .unwrap()
                .as_str()
                .to_owned();
            assert!(work.starts_with("work-"), "{work}");

            let lines = vec![
                json!({"id":1,"ts_ms":1_000,"event":"begin","tool":"txn.begin","args":"purpose=browser-only work","txn":txn_id.as_str(),"transport":"loopback"}),
                json!({"id":2,"ts_ms":1_001,"event":"begin","tool":"browser.open","txn":txn_id.as_str(),"transport":"loopback"}),
                json!({"id":3,"ts_ms":1_002,"event":"end","ok":true,"txn":txn_id.as_str(),"transport":"loopback"}),
                json!({"id":4,"ts_ms":2_000,"event":"begin","tool":"txn.begin","args":"purpose=old work","txn":"txn-gone","transport":"loopback"}),
                json!({"id":5,"ts_ms":2_001,"event":"begin","tool":"files.read","txn":"txn-gone","transport":"loopback"}),
            ];
            let facts = txn_facts(&fixture.app_state(), Some(&lines), 3_000);
            let live = facts
                .iter()
                .find(|fact| fact.id == txn_id.as_str())
                .expect("the live record is listed");
            assert!(live.retained);
            assert_eq!(live.work_session.as_deref(), Some(work.as_str()));
            let audit_only = facts
                .iter()
                .find(|fact| fact.id == "txn-gone")
                .expect("the audit-only record is listed");
            assert!(!audit_only.retained);
            assert_eq!(audit_only.work_session, None);
        }

        #[tokio::test]
        async fn panel_workspace_selects_events_by_recorded_work_id() {
            let fixture = RouteFixture::new("panel-t3-workspace-select").await;
            let txn_id = fixture.working("browser-only work", None);
            let work = fixture
                .txns
                .get(&txn_id)
                .unwrap()
                .work_session()
                .unwrap()
                .as_str()
                .to_owned();

            write_audit(
                &fixture.fixture,
                &[
                    json!({"id":1,"ts_ms":1_000,"event":"begin","tool":"txn.begin","args":"purpose=browser-only work","txn":txn_id.as_str(),"transport":"loopback"}),
                    json!({"id":2,"ts_ms":1_001,"event":"begin","tool":"browser.open","txn":txn_id.as_str(),"transport":"loopback"}),
                    json!({"id":3,"ts_ms":1_002,"event":"end","ok":true,"txn":txn_id.as_str(),"transport":"loopback"}),
                    json!({"id":4,"ts_ms":2_000,"event":"begin","tool":"browser.open","transport":"loopback"}),
                    json!({"id":5,"ts_ms":2_001,"event":"end","ok":true,"transport":"loopback"}),
                ],
            );

            let path = format!("/api/panel/workspace?session={work}");
            let (status, value) =
                send(fixture.app.clone(), fixture.request("GET", &path, None)).await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(value["missing_session"], false, "{value}");
            assert_eq!(value["selected_session"], work, "{value}");
            let events = value["events"].as_array().expect("workspace events");
            assert_eq!(events.len(), 1, "{value}");
            assert_eq!(events[0]["session"], work, "{value}");
            let sessions = value["sessions"].as_array().expect("workspace sessions");
            let work_session = sessions
                .iter()
                .find(|session| session["id"] == work)
                .expect("the work session is listed");
            assert_eq!(work_session["kind"], "work");

            let wrong = "/api/panel/workspace?session=work-deadbeef-999";
            let (status, value) =
                send(fixture.app.clone(), fixture.request("GET", wrong, None)).await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(value["missing_session"], true, "{value}");
            assert_eq!(
                value["events"].as_array().expect("workspace events").len(),
                0,
                "{value}"
            );
        }

        #[tokio::test]
        async fn panel_session_end_commits_a_work_record() {
            let fixture = RouteFixture::new("panel-t3-work-end").await;
            let txn_id = fixture.working("browser-only work", None);
            let work = fixture
                .txns
                .get(&txn_id)
                .unwrap()
                .work_session()
                .unwrap()
                .as_str()
                .to_owned();
            let before = fixture.audit().len();

            let path = format!("/api/panel/session/{work}/end");
            let (status, value) =
                send(fixture.app.clone(), fixture.request("POST", &path, None)).await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(value["txn"], txn_id.as_str());
            assert_eq!(value["state"], "committed");
            assert_eq!(
                fixture.txns.get(&txn_id).unwrap().state(),
                TxnState::Committed
            );
            assert_eq!(fixture.txns.working_count(), 0);
            let audit = fixture.audit();
            let rows = &audit[before..];
            assert_eq!(rows.len(), 2, "{rows:?}");
            assert_eq!(rows[0]["tool"], "txn.commit");
            assert_eq!(rows[0]["txn"], txn_id.as_str());
            assert_eq!(rows[1]["event"], "end");
            assert_eq!(rows[1]["outcome"], "committed");
        }

        #[tokio::test]
        async fn browser_and_terminal_endpoints_refuse_work_ids() {
            let fixture = RouteFixture::new("panel-t3-refuse-work").await;
            let _ = fixture.working("browser-only work", None);
            let work = fixture
                .txns
                .working()
                .first()
                .unwrap()
                .work_session()
                .unwrap()
                .as_str()
                .to_owned();

            let path = format!("/api/panel/browser?session={work}");
            let (status, value) =
                send(fixture.app.clone(), fixture.request("GET", &path, None)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{value}");
            assert_eq!(value["error"], "unknown_session");

            let path = format!("/api/terminal/{work}/read");
            let (status, value) =
                send(fixture.app.clone(), fixture.request("GET", &path, None)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{value}");
            assert_eq!(value["error"], "invalid_session");
        }

        #[tokio::test]
        async fn panel_txn_abort_refuses_before_ending_when_audit_is_unwritable() {
            let fixture = RouteFixture::new("panel-txn-abort-audit").await;
            let id = fixture.working("must remain working", None);
            let path = fixture.fixture.config.data.join("events.jsonl");
            fs::write(&path, "").expect("the audit starts writable");
            let backup = fixture.fixture.config.data.join("events.before-block");
            fs::rename(&path, &backup).expect("the audit is moved aside");
            fs::create_dir(&path).expect("the audit path is occupied");

            let (status, html) = send_raw(
                fixture.app.clone(),
                abort_form_with(&id, Some(&fixture.token), true),
            )
            .await;
            assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{html}");
            assert!(html.contains("The abort was not recorded"), "{html}");
            assert!(html.contains("No change was made"), "{html}");
            assert!(
                !html.contains(r#""error""#),
                "the browser never sees the JSON error body: {html}"
            );
            assert_eq!(
                fixture.txns.get(&id).expect("the record remains").state(),
                TxnState::Working
            );
            assert_eq!(fixture.txns.working_count(), 1);
        }

        #[tokio::test]
        async fn panel_update_failure_answers_a_page_with_the_reason_and_a_way_back() {
            let fixture = RouteFixture::new("panel-update-failure").await;
            let request = Request::builder()
                .method("POST")
                .uri("/api/panel/update")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!("panel_token={}", fixture.token)))
                .expect("the update request builds");

            let (status, html) = send_raw(fixture.app.clone(), peer(request)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{html}");
            assert!(html.starts_with("<!DOCTYPE html>"), "{html}");
            assert!(html.contains("The update check did not start"), "{html}");
            assert!(
                html.contains("No update source is configured on this device."),
                "the page carries the reason: {html}"
            );
            assert!(
                html.contains(r#"href="/console-app#updates""#),
                "the page carries the way back: {html}"
            );
            assert!(
                !html.contains(r#""error""#),
                "never the JSON sentence: {html}"
            );
        }

        struct Events {
            rx: mpsc::UnboundedReceiver<PanelTestEvent>,
            seen: Vec<PanelTestEvent>,
        }

        impl Events {
            async fn wait(&mut self, tool: &str, stage: &str) -> Result<PanelTestEvent, String> {
                if let Some(event) = self
                    .seen
                    .iter()
                    .find(|event| event.tool == tool && event.stage == stage)
                {
                    return Ok(event.clone());
                }
                tokio::time::timeout(DEADLINE, async {
                    while let Some(event) = self.rx.recv().await {
                        let found = event.tool == tool && event.stage == stage;
                        self.seen.push(event.clone());
                        if found {
                            return Ok(event);
                        }
                    }
                    Err("the checkpoint channel closed".to_owned())
                })
                .await
                .map_err(|_| format!("positive checkpoint {tool}/{stage} never arrived"))?
            }

            fn drain(&mut self) {
                while let Ok(event) = self.rx.try_recv() {
                    self.seen.push(event);
                }
            }
        }

        fn control(holds: &[(&'static str, &'static str)]) -> (Arc<PanelTestControl>, Events) {
            let (events, rx) = mpsc::unbounded_channel();
            let gates = holds
                .iter()
                .map(|key| (*key, Arc::new(Semaphore::new(0))))
                .collect();
            (
                Arc::new(PanelTestControl { events, gates }),
                Events {
                    rx,
                    seen: Vec::new(),
                },
            )
        }

        fn release_all(control: &PanelTestControl) {
            for gate in control.gates.values() {
                gate.add_permits(16);
            }
        }

        async fn controlled(
            app: Router,
            request: Request<Body>,
            control: Arc<PanelTestControl>,
        ) -> (StatusCode, Value) {
            PANEL_TEST_CONTROL.scope(control, send(app, request)).await
        }

        async fn join_route(
            mut pending: tokio::task::JoinHandle<(StatusCode, Value)>,
        ) -> Result<(StatusCode, Value), String> {
            match tokio::time::timeout(DEADLINE, &mut pending).await {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(_) => {
                    pending.abort();
                    let _ = pending.await;
                    Err("the real route did not finish before its deadline".to_owned())
                }
            }
        }

        #[tokio::test]
        async fn panel_calls_full_capacity_denies_all_required_routes_before_io() {
            let fixture = RouteFixture::new("panel-calls-full-capacity").await;
            for _ in 0..MAX_OPEN_TXNS {
                fixture
                    .txns
                    .begin(
                        Holder::install(),
                        "occupied device work",
                        None,
                        None,
                        now_ms(),
                    )
                    .unwrap();
            }
            // Bootstrap is legal even while the working-record cap is full.
            let session = fixture.open().await;
            let (control, mut events) = control(&[]);
            let mut statuses = Vec::new();
            let mut errors = Vec::new();
            for (method, path, body) in [
                (
                    "POST",
                    format!("/api/terminal/{session}/write"),
                    Some(json!({"data":"forbidden payload\n"})),
                ),
                (
                    "GET",
                    format!("/api/terminal/{session}/read?cursor=0&wait_ms=0"),
                    None,
                ),
                (
                    "POST",
                    format!("/api/terminal/{session}/resize"),
                    Some(json!({"rows":37,"cols":101})),
                ),
                (
                    "POST",
                    format!("/api/terminal/{session}/close"),
                    Some(json!({})),
                ),
            ] {
                let (status, value) = controlled(
                    fixture.app.clone(),
                    fixture.request(method, &path, body),
                    Arc::clone(&control),
                )
                .await;
                statuses.push(status);
                errors.push(value["error"].clone());
            }
            events.drain();
            let (_, list) = send(
                fixture.app.clone(),
                fixture.request("GET", "/api/terminal", None),
            )
            .await;
            let row = list["sessions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["id"] == session);
            let untagged = fixture
                .audit()
                .into_iter()
                .filter(|line| {
                    line["event"] == "begin"
                        && line["decision"] == "allow"
                        && [
                            "terminal.write",
                            "terminal.read",
                            "terminal.resize",
                            "terminal.close",
                        ]
                        .contains(&line["tool"].as_str().unwrap_or_default())
                        && line["txn"].is_null()
                })
                .count();
            println!(
                "PANEL_CAPACITY {}",
                json!({"statuses":statuses.iter().map(|status|status.as_u16()).collect::<Vec<_>>(),"errors":errors,"dispatches":events.seen.iter().filter(|event|event.stage=="dispatch").count(),"untagged_allows":untagged})
            );
            assert_eq!(
                statuses,
                vec![StatusCode::CONFLICT; 4],
                "all four protected production routes must reject capacity"
            );
            assert_eq!(errors, vec![json!("too_many_txns"); 4]);
            assert!(
                events.seen.iter().all(|event| event.stage != "dispatch"),
                "no terminal operation was dispatched: {:?}",
                events.seen
            );
            assert_eq!(
                untagged, 0,
                "a required route must not write an untagged allow"
            );
            assert!(
                row.is_some(),
                "capacity refusal keeps the public session row"
            );
            let native = fixture.terminal.list();
            let native = native
                .iter()
                .find(|row| row.id.as_str() == session)
                .expect("capacity refusal keeps the real native session");
            assert_eq!(native.rows, 24);
            assert_eq!(native.cols, 80);
            assert_eq!(fixture.txns.working_count(), MAX_OPEN_TXNS);
            assert!(fixture.txns.get(&TxnId::new("txn-test-21")).is_none());
        }

        #[tokio::test]
        async fn panel_calls_failed_resize_receipt_counts_one_call_and_one_failure() {
            let fixture = RouteFixture::new("panel-calls-failed-resize").await;
            let session = fixture.open().await;
            let (control, mut events) = control(&[]);
            let (status, _) = controlled(
                fixture.app.clone(),
                fixture.request(
                    "POST",
                    &format!("/api/terminal/{session}/resize"),
                    Some(json!({"rows":0,"cols":80})),
                ),
                control,
            )
            .await;
            events.drain();
            assert_eq!(status, StatusCode::BAD_REQUEST);
            let receipts: Vec<_> = events
                .seen
                .iter()
                .filter_map(|event| event.receipt.as_ref())
                .collect();
            assert_eq!(receipts.len(), 1);
            println!("PANEL_RESIZE_RECEIPT {}", receipts[0]);
            assert_eq!(receipts[0]["observed"]["calls"], 1);
            assert_eq!(receipts[0]["observed"]["failures"], 1);
            assert_eq!(receipts[0]["state"], "aborted");
        }

        struct Overlap {
            mid_state: TxnState,
            receipt: Value,
            ending_rows: usize,
            first_status: StatusCode,
            last_status: StatusCode,
        }

        async fn overlap_case(
            creator_read: bool,
            creator_first: bool,
            failed_borrower: bool,
        ) -> Result<Overlap, String> {
            let fixture = RouteFixture::new("panel-calls-overlap").await;
            let session = fixture.open().await;
            let creator_tool = if creator_read {
                "terminal.read"
            } else {
                "terminal.write"
            };
            let borrower_tool = if failed_borrower {
                "terminal.resize"
            } else if creator_read {
                "terminal.write"
            } else {
                "terminal.read"
            };
            let (control, mut events) =
                control(&[(creator_tool, "before_end"), (borrower_tool, "before_end")]);
            let creator_request = if creator_read {
                fixture.request(
                    "GET",
                    &format!("/api/terminal/{session}/read?cursor=0&wait_ms=15000"),
                    None,
                )
            } else {
                fixture.request(
                    "POST",
                    &format!("/api/terminal/{session}/write"),
                    Some(json!({"data":"lease marker\n"})),
                )
            };
            let mut creator = Some(tokio::spawn(controlled(
                fixture.app.clone(),
                creator_request,
                Arc::clone(&control),
            )));
            let mut borrower = None;
            let result = async {
                let admitted = events.wait(creator_tool, "dispatch").await?;
                let txn = admitted.txn.ok_or("the creator must have a transaction")?;
                let borrower_request = if failed_borrower {
                    fixture.request(
                        "POST",
                        &format!("/api/terminal/{session}/resize"),
                        Some(json!({"rows":0,"cols":80})),
                    )
                } else if creator_read {
                    fixture.request(
                        "POST",
                        &format!("/api/terminal/{session}/write"),
                        Some(json!({"data":"lease marker\n"})),
                    )
                } else {
                    fixture.request(
                        "GET",
                        &format!("/api/terminal/{session}/read?cursor=0&wait_ms=0"),
                        None,
                    )
                };
                borrower = Some(tokio::spawn(controlled(
                    fixture.app.clone(),
                    borrower_request,
                    Arc::clone(&control),
                )));
                let joined = events.wait(borrower_tool, "dispatch").await?;
                if joined.txn.as_ref() != Some(&txn) {
                    return Err(
                        "overlapping requests did not join the same real transaction".to_owned(),
                    );
                }
                events.wait(creator_tool, "before_end").await?;
                events.wait(borrower_tool, "before_end").await?;
                let first_tool = if creator_first {
                    creator_tool
                } else {
                    borrower_tool
                };
                control.gates[&(first_tool, "before_end")].add_permits(1);
                let first = if creator_first {
                    creator.take().unwrap()
                } else {
                    borrower.take().unwrap()
                };
                let (first_status, _) = join_route(first).await?;
                let mid_state = fixture
                    .txns
                    .get(&txn)
                    .ok_or("the shared record vanished")?
                    .state();
                let last_tool = if creator_first {
                    borrower_tool
                } else {
                    creator_tool
                };
                control.gates[&(last_tool, "before_end")].add_permits(1);
                let last = if creator_first {
                    borrower.take().unwrap()
                } else {
                    creator.take().unwrap()
                };
                let (last_status, _) = join_route(last).await?;
                events.drain();
                let receipts: Vec<_> = events
                    .seen
                    .iter()
                    .filter_map(|event| event.receipt.clone())
                    .collect();
                if receipts.len() != 1 {
                    return Err(format!(
                        "expected exactly one actual ending receipt, got {}",
                        receipts.len()
                    ));
                }
                let ending_rows = fixture
                    .audit()
                    .iter()
                    .filter(|line| {
                        line["event"] == "begin"
                            && ["txn.commit", "txn.abort"]
                                .contains(&line["tool"].as_str().unwrap_or_default())
                            && line["txn"] == txn.as_str()
                    })
                    .count();
                Ok(Overlap {
                    mid_state,
                    receipt: receipts[0].clone(),
                    ending_rows,
                    first_status,
                    last_status,
                })
            }
            .await;
            release_all(&control);
            for pending in [creator, borrower].into_iter().flatten() {
                let _ = join_route(pending).await;
            }
            result
        }

        #[tokio::test]
        async fn panel_calls_both_completion_orders_keep_all_admitted_observations() {
            let mut results = Vec::new();
            for case in [
                (true, false, false),
                (false, true, false),
                (false, true, true),
                (false, false, true),
            ] {
                results.push((case, overlap_case(case.0, case.1, case.2).await));
            }
            for (case, result) in &results {
                if let Ok(observed) = result {
                    println!(
                        "PANEL_INTERLEAVE {}",
                        json!({"creator_read":case.0,"creator_first":case.1,"failed_borrower":case.2,"mid_state":format!("{:?}",observed.mid_state),"receipt":observed.receipt,"ending_rows":observed.ending_rows})
                    );
                }
            }
            for ((_, creator_first, failed), result) in results {
                let observed = result.unwrap_or_else(|error| {
                    panic!("controlled production interleave failed: {error}")
                });
                assert_eq!(
                    observed.mid_state,
                    TxnState::Working,
                    "the first finisher must leave the shared unit open"
                );
                assert_eq!(observed.receipt["observed"]["calls"], 2);
                assert_eq!(
                    observed.receipt["observed"]["failures"],
                    if failed { 1 } else { 0 }
                );
                assert_eq!(
                    observed.receipt["state"],
                    if failed { "aborted" } else { "committed" }
                );
                assert_eq!(observed.ending_rows, 1);
                assert_eq!(
                    observed.first_status,
                    if failed && !creator_first {
                        StatusCode::BAD_REQUEST
                    } else {
                        StatusCode::OK
                    }
                );
                assert_eq!(
                    observed.last_status,
                    if failed && creator_first {
                        StatusCode::BAD_REQUEST
                    } else {
                        StatusCode::OK
                    }
                );
            }
        }

        #[tokio::test]
        async fn panel_calls_borrow_explicit_units_even_by_panel_at_full_capacity() {
            for by in [
                Holder {
                    kind: HolderKind::Token,
                    token_id: Some("srm_external".to_owned()),
                },
                Holder::panel(),
            ] {
                let fixture = RouteFixture::new("panel-calls-external").await;
                let session = fixture.open().await;
                let external = fixture
                    .txns
                    .begin(
                        by,
                        "explicit external work",
                        Some(SessionRef::new(&session)),
                        None,
                        now_ms(),
                    )
                    .unwrap();
                for _ in 1..MAX_OPEN_TXNS {
                    fixture
                        .txns
                        .begin(
                            Holder::install(),
                            "occupied device work",
                            None,
                            None,
                            now_ms(),
                        )
                        .unwrap();
                }
                let (status, value) = send(
                    fixture.app.clone(),
                    fixture.request(
                        "POST",
                        &format!("/api/terminal/{session}/resize"),
                        Some(json!({"rows":31,"cols":91})),
                    ),
                )
                .await;
                assert_eq!(status, StatusCode::OK, "{value}");
                let record = fixture.txns.get(external.id()).unwrap();
                assert_eq!(
                    record.state(),
                    TxnState::Working,
                    "an explicit record never becomes panel-auto-owned"
                );
                assert_eq!(record.calls(), 1);
                assert_eq!(fixture.txns.working_count(), MAX_OPEN_TXNS);
            }
        }

        #[tokio::test]
        async fn panel_calls_unknown_close_has_typed_absence_before_and_after_admission() {
            let fixture = RouteFixture::new("panel-calls-unknown-close").await;
            let session = fixture.open().await;
            let (control, mut events) = control(&[("terminal.close", "dispatch")]);
            let pending = tokio::spawn(controlled(
                fixture.app.clone(),
                fixture.request(
                    "POST",
                    &format!("/api/terminal/{session}/close"),
                    Some(json!({})),
                ),
                Arc::clone(&control),
            ));
            let reached = events.wait("terminal.close", "dispatch").await;
            let actual_close = send(
                fixture.app.clone(),
                fixture.request(
                    "POST",
                    &format!("/api/terminal/{session}/close"),
                    Some(json!({})),
                ),
            )
            .await;
            release_all(&control);
            let resumed = join_route(pending).await;
            reached.expect("the first close was admitted before the real competing close");
            assert_eq!(actual_close.0, StatusCode::OK);
            let (status, value) = resumed.unwrap();
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(value["error"], "unknown_session");
            let before = fixture.audit().len();
            let (status, value) = send(
                fixture.app.clone(),
                fixture.request(
                    "POST",
                    &format!("/api/terminal/{session}/close"),
                    Some(json!({})),
                ),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(value["error"], "unknown_session");
            assert!(fixture.audit()[before..]
                .iter()
                .all(|line| line["event"] != "begin" || line["decision"] != "allow"));
            assert_eq!(fixture.txns.working_count(), 0);
        }

        #[tokio::test]
        async fn panel_calls_audit_failure_never_dispatches_or_leaks_a_reserved_unit() {
            let fixture = RouteFixture::new("panel-calls-audit-failure").await;
            let session = fixture.open().await;
            let path = fixture.fixture.config.data.join("events.jsonl");
            let backup = fixture
                .fixture
                .config
                .data
                .join("owned-events.before-block");
            assert_eq!(path.parent().unwrap(), fixture.fixture.config.data);
            fs::rename(&path, &backup).unwrap();
            fs::create_dir(&path).unwrap();
            let (control, mut events) = control(&[]);
            let (status, value) = controlled(
                fixture.app.clone(),
                fixture.request(
                    "POST",
                    &format!("/api/terminal/{session}/write"),
                    Some(json!({"data":"must not dispatch\n"})),
                ),
                control,
            )
            .await;
            events.drain();
            assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
            assert_eq!(value["error"], "audit_unwritable");
            assert!(events.seen.iter().all(|event| event.stage != "dispatch"));
            let record = fixture.txns.get(&TxnId::new("txn-test-1")).unwrap();
            assert_eq!(
                (record.calls(), record.failures(), record.refusals()),
                (0, 0, 1)
            );
            assert_eq!(record.state(), TxnState::Aborted);
            assert_eq!(fixture.txns.working_count(), 0);
        }

        #[tokio::test]
        async fn panel_calls_cancel_after_allow_releases_unit_without_inventing_failure() {
            let fixture = RouteFixture::new("panel-calls-cancel").await;
            let session = fixture.open().await;
            let (control, mut events) = control(&[("terminal.read", "dispatch")]);
            let pending = tokio::spawn(controlled(
                fixture.app.clone(),
                fixture.request(
                    "GET",
                    &format!("/api/terminal/{session}/read?cursor=0&wait_ms=15000"),
                    None,
                ),
                Arc::clone(&control),
            ));
            let reached = events.wait("terminal.read", "dispatch").await;
            pending.abort();
            release_all(&control);
            let joined = pending.await;
            let event = reached.expect("a positive allow-before-dispatch checkpoint");
            assert!(joined.unwrap_err().is_cancelled());
            let record = fixture.txns.get(&event.txn.unwrap()).unwrap();
            assert_eq!(record.state(), TxnState::Aborted);
            assert_eq!((record.calls(), record.failures()), (1, 0));
            assert_eq!(fixture.txns.working_count(), 0);
        }

        #[tokio::test]
        async fn panel_calls_known_outcome_cancellation_preserves_observed_results() {
            let mut observations = Vec::new();
            for (rows, expected_state, expected_failures, expected_native) in [
                (33, TxnState::Committed, 0, (33, 99)),
                (0, TxnState::Aborted, 1, (24, 80)),
            ] {
                let fixture = RouteFixture::new("panel-calls-known-outcome-cancel").await;
                let session = fixture.open().await;
                let (control, mut events) = control(&[("terminal.resize", "before_end")]);
                let pending = tokio::spawn(controlled(
                    fixture.app.clone(),
                    fixture.request(
                        "POST",
                        &format!("/api/terminal/{session}/resize"),
                        Some(json!({"rows":rows,"cols":99})),
                    ),
                    Arc::clone(&control),
                ));
                let reached = events.wait("terminal.resize", "before_end").await;
                // Observe the real dispatch's metadata and counters while its ending is parked.
                let native = fixture
                    .terminal
                    .list()
                    .into_iter()
                    .find(|row| row.id.as_str() == session)
                    .map(|row| (row.rows, row.cols));
                let before = reached
                    .as_ref()
                    .ok()
                    .and_then(|event| event.txn.as_ref())
                    .and_then(|id| fixture.txns.get(id))
                    .map(|record| (record.calls(), record.failures(), record.refusals()));
                pending.abort();
                release_all(&control);
                let joined = pending.await;
                let event = reached.expect("the actual resize returned before the ending fence");
                let txn = event
                    .txn
                    .expect("the admitted actual resize carries a transaction");
                let record = fixture
                    .txns
                    .get(&txn)
                    .expect("Drop keeps the actual ended record");
                let slot_clear = fixture
                    .txns
                    .working_on(&SessionRef::new(&session))
                    .is_none();
                let audit = fixture.audit();
                let begin = audit
                    .iter()
                    .find(|line| {
                        line["event"] == "begin"
                            && line["decision"] == "allow"
                            && line["tool"] == "terminal.resize"
                            && line["txn"] == txn.as_str()
                    })
                    .expect("the allow audit preceded the actual resize");
                let call_tails = audit
                    .iter()
                    .filter(|line| line["event"] == "end" && line["id"] == begin["id"])
                    .count();
                let unit_tails = audit
                    .iter()
                    .filter(|line| {
                        ["txn.commit", "txn.abort"]
                            .contains(&line["tool"].as_str().unwrap_or_default())
                            && line["txn"] == txn.as_str()
                    })
                    .count();
                let cancelled = joined
                    .as_ref()
                    .err()
                    .is_some_and(tokio::task::JoinError::is_cancelled);
                let actual = json!({"rows_requested":rows,"native_before_cancel":native,"counts_before_cancel":before,"state":format!("{:?}",record.state()),"calls":record.calls(),"failures":record.failures(),"refusals":record.refusals(),"working":fixture.txns.working_count(),"slot_clear":slot_clear,"retained":fixture.txns.retained_count(),"call_tails":call_tails,"unit_tails":unit_tails,"joined_cancelled":cancelled});
                observations.push((
                    expected_state,
                    expected_failures,
                    expected_native,
                    native,
                    before,
                    record,
                    fixture.txns.working_count(),
                    slot_clear,
                    fixture.txns.retained_count(),
                    call_tails,
                    unit_tails,
                    cancelled,
                    actual,
                ));
            }
            // Both positive fences are reached and both tasks are cancelled/joined before assertions.
            for observation in &observations {
                println!("PANEL_KNOWN_CANCEL {}", observation.12);
            }
            for (
                expected_state,
                expected_failures,
                expected_native,
                native,
                before,
                record,
                working,
                slot_clear,
                retained,
                call_tails,
                unit_tails,
                cancelled,
                _,
            ) in observations
            {
                assert!(cancelled);
                assert_eq!(native, Some(expected_native));
                assert_eq!(before, Some((1, expected_failures, 0)));
                assert_eq!(record.state(), expected_state);
                assert_eq!(
                    (record.calls(), record.failures(), record.refusals()),
                    (1, expected_failures, 0)
                );
                assert_eq!(working, 0);
                assert!(slot_clear);
                assert_eq!(
                    retained, 1,
                    "the actual registry retains precisely one declaration"
                );
                assert_eq!(call_tails, 0, "Drop does not invent a completed call audit");
                assert_eq!(
                    unit_tails, 0,
                    "Drop does not invent a durable transaction ending audit"
                );
            }
        }
    }

    #[cfg(unix)]
    mod close_goal {
        use super::*;
        use std::sync::mpsc;

        struct GoalFixture {
            app: Arc<AppState>,
            _fixture: Fixture,
        }

        impl GoalFixture {
            fn new(label: &str) -> Self {
                let fixture = fixture(label, None);
                fixture.store.save(&fixture.store.initial()).unwrap();
                let app = Arc::new(AppState {
                    token: None,
                    store: fixture.store.clone(),
                    release: fixture.config.release(),
                    helper: None,
                    data: fixture.config.data.clone(),
                    files_root: fixture.config.files_root.clone(),
                    port: 0,
                    panel_token: "test-panel-token".to_owned(),
                    bootstrap_tickets: Arc::new(std::sync::Mutex::new(
                        std::collections::HashMap::new(),
                    )),
                    boot: 1,
                    audit: Arc::new(crate::mcp::Audit::new(&fixture.config.data)),
                    supervised: false,
                    restart: restart::none(),
                    terminal: Arc::new(terminal::PtyRegistry::new(
                        fixture.store.clone(),
                        Arc::new(tokio::sync::Mutex::new(())),
                        terminal::Limits::default(),
                    )),
                    browser: Arc::new(browser::BrowserRegistry::new(
                        &fixture.config.data,
                        &fixture.config.install,
                    )),
                    txns: Arc::new(crate::txns::TxnRegistry::new("close-panel")),
                    baselines: Arc::new(Baselines::new()),
                    bus: None,
                    console_auth: crate::ops_console::ConsoleAuth::default(),
                });
                Self {
                    app,
                    _fixture: fixture,
                }
            }

            async fn registered_session(&self) -> terminal::SessionId {
                self.app
                    .terminal
                    .create(
                        Holder::panel(),
                        Some("umbrella goal"),
                        terminal::CreateTarget::Pty {
                            shell: Some("/bin/true"),
                        },
                        24,
                        80,
                    )
                    .await
                    .expect("the actual registered session opens")
            }

            async fn end_during_close(&self, state: TxnState) -> Value {
                let session = self.registered_session().await;
                let open =
                    panel_transaction(&self.app, &session).expect("the actual panel helper begins");
                assert!(open.owned);
                let app = Arc::clone(&self.app);
                let (checked, checked_rx) = mpsc::channel();
                let (release, release_rx) = mpsc::channel();
                let ending = std::thread::spawn(move || {
                    crate::txns::AFTER_GOAL_PRESENCE_CHECK.with(|hook| {
                        *hook.borrow_mut() = Some(Box::new(move || {
                            checked
                                .send(())
                                .expect("the scheduler observes panel presence");
                            release_rx
                                .recv()
                                .expect("the scheduler releases panel ending");
                        }));
                    });
                    let goal =
                        crate::txns::goal_now(&app.terminal, &app.txns.get(&open.id).unwrap());
                    // The actual panel metadata helper feeds the actual registry ending/receipt,
                    // the same production boundary panel_call_end uses for both ending states.
                    app.txns.end(
                        &open.id,
                        &Holder::panel(),
                        state,
                        (state == TxnState::Aborted).then_some("the panel operation failed"),
                        goal,
                        20,
                    )
                });
                let checked = checked_rx.recv_timeout(Duration::from_secs(10));
                let closed = self.app.terminal.close(&session).await;
                let released = release.send(());
                let ending = ending.join();
                checked.expect("panel ending reached the old presence/goal boundary");
                closed.expect("the real registered session closes");
                released.expect("panel ending resumes after close");
                ending
                    .expect("the panel ending returns")
                    .expect("the panel may end its own transaction")
                    .to_json()
            }
        }

        #[tokio::test]
        async fn close_goal_panel_commit_during_close_keeps_the_original_goal() {
            let fixture = GoalFixture::new("close-goal-panel-commit");
            let receipt = fixture.end_during_close(TxnState::Committed).await;
            assert_eq!(receipt["state"], "committed");
            assert_eq!(receipt["goal_at_start"]["text"], "umbrella goal");
            assert!(
                receipt.get("goal_at_end").is_none(),
                "a panel close is not a goal clear: {receipt}"
            );
        }

        #[tokio::test]
        async fn close_goal_panel_abort_during_close_keeps_the_original_goal() {
            let fixture = GoalFixture::new("close-goal-panel-abort");
            let receipt = fixture.end_during_close(TxnState::Aborted).await;
            assert_eq!(receipt["state"], "aborted");
            assert_eq!(receipt["reason"], "the panel operation failed");
            assert_eq!(receipt["goal_at_start"]["text"], "umbrella goal");
            assert!(
                receipt.get("goal_at_end").is_none(),
                "a panel close is not a goal clear: {receipt}"
            );
        }

        #[tokio::test]
        async fn close_goal_panel_implicit_begin_after_close_leaves_no_record_or_id() {
            let fixture = GoalFixture::new("close-goal-panel-begin");
            let session = fixture.registered_session().await;
            let app = Arc::clone(&fixture.app);
            let named = session.clone();
            let (checked, checked_rx) = mpsc::channel();
            let (release, release_rx) = mpsc::channel();
            let beginning = std::thread::spawn(move || {
                crate::http::panel_call::AFTER_PANEL_BEGIN_CHECK.with(|hook| {
                    *hook.borrow_mut() = Some(Box::new(move || {
                        checked
                            .send(())
                            .expect("the scheduler observes the panel begin check");
                        release_rx
                            .recv()
                            .expect("the scheduler releases panel begin");
                    }));
                });
                panel_transaction(&app, &named)
            });
            let checked = checked_rx.recv_timeout(Duration::from_secs(10));
            let closed = fixture.app.terminal.close(&session).await;
            let released = release.send(());
            let beginning = beginning.join();
            checked.expect("the panel begin reached its old check/goal boundary");
            closed.expect("the actual registered session closes");
            released.expect("the panel begin resumes after close");
            assert!(
                matches!(
                    beginning.expect("the panel begin returns"),
                    Err(crate::txns::PanelAdmissionError::SessionMissing)
                ),
                "a closed session must not admit an implicit panel begin"
            );
            assert_eq!(fixture.app.txns.working_count(), 0);
            assert_eq!(
                fixture
                    .app
                    .txns
                    .working_on(&SessionRef::new(session.as_str())),
                None
            );
            let next_session = fixture.registered_session().await;
            let next = panel_transaction(&fixture.app, &next_session)
                .expect("a registered session still begins");
            assert_eq!(
                next.id.as_str(),
                "txn-close-panel-1",
                "the missing session minted no id"
            );
            assert!(next.owned);
        }

        #[tokio::test]
        async fn close_goal_panel_explicit_clear_and_missing_session_remain_distinct() {
            for state in [TxnState::Committed, TxnState::Aborted] {
                for clear in [true, false] {
                    let fixture = GoalFixture::new("close-goal-panel-clear-or-missing");
                    let session = fixture.registered_session().await;
                    let open = panel_transaction(&fixture.app, &session).unwrap();
                    if clear {
                        fixture
                            .app
                            .terminal
                            .set_goal(&session, None, &Holder::panel(), 30)
                            .unwrap();
                    } else {
                        fixture.app.terminal.close(&session).await.unwrap();
                    }
                    let goal = crate::txns::goal_now(
                        &fixture.app.terminal,
                        &fixture.app.txns.get(&open.id).unwrap(),
                    );
                    let receipt = fixture
                        .app
                        .txns
                        .end(&open.id, &Holder::panel(), state, None, goal, 40)
                        .unwrap()
                        .to_json();
                    assert_eq!(receipt["goal_at_start"]["text"], "umbrella goal");
                    assert_eq!(
                        receipt.get("goal_at_end").is_some(),
                        clear,
                        "only an explicit clear adds the field: {receipt}"
                    );
                    if clear {
                        assert!(receipt["goal_at_end"].is_null());
                    }
                }
            }
        }

        #[tokio::test]
        async fn close_goal_panel_begin_keeps_existing_winner_ownership_and_present_empty_goal() {
            let fixture = GoalFixture::new("close-goal-panel-reuse");
            let own_session = fixture.registered_session().await;
            let own = panel_transaction(&fixture.app, &own_session).unwrap();
            let reused = panel_transaction(&fixture.app, &own_session).unwrap();
            assert_eq!(reused.id, own.id);
            assert!(
                reused.owned,
                "the panel's existing transaction stays panel-owned"
            );
            let client_session = fixture.registered_session().await;
            let by = Holder {
                kind: summrise_core::HolderKind::Token,
                token_id: Some("srm_client".to_owned()),
            };
            let client = fixture
                .app
                .txns
                .begin(
                    by,
                    "client work",
                    Some(SessionRef::new(client_session.as_str())),
                    fixture.app.terminal.goal_of(&client_session),
                    1,
                )
                .unwrap();
            let reused = panel_transaction(&fixture.app, &client_session).unwrap();
            assert_eq!(reused.id, *client.id());
            assert!(
                !reused.owned,
                "the panel must not end another author's existing record"
            );
            let empty_session = fixture.registered_session().await;
            fixture
                .app
                .terminal
                .set_goal(&empty_session, None, &Holder::panel(), 30)
                .unwrap();
            let empty = panel_transaction(&fixture.app, &empty_session)
                .expect("a present session without a goal is valid");
            assert!(fixture
                .app
                .txns
                .get(&empty.id)
                .unwrap()
                .goal_at_start()
                .is_none());
            assert_eq!(fixture.app.txns.working_count(), 3);
        }
    }

    mod panel_workspace_api {
        use super::*;

        struct WorkspaceApiFixture {
            app: Router,
            token: String,
            _fixture: Fixture,
            _txns: Arc<crate::txns::TxnRegistry>,
        }

        impl WorkspaceApiFixture {
            async fn new(label: &str) -> Self {
                let fixture = fixture(label, None);
                fixture.store.save(&fixture.store.initial()).unwrap();
                let (app, txns) = fixture.app_and_txns();
                txns.begin(
                    Holder::install(),
                    "workspace session",
                    Some(SessionRef::new("session-a")),
                    None,
                    now_ms(),
                )
                .expect("the workspace fixture has transaction capacity");

                let token = boot_token(app.clone()).await;

                let mut lines = Vec::new();
                for index in 0_u64..55 {
                    let id = index * 2 + 1;
                    let at = 1_700_000_000_000 + index * 1_000;
                    lines.push(call_begin(
                        id,
                        at,
                        "terminal.write",
                        Some("session=session-a command=echo workspace"),
                    ));
                    lines.push(call_end(id, at + 1, true, None));
                }
                for index in 0_u64..2 {
                    let id = index * 2 + 1_000;
                    let at = 1_700_000_100_000 + index * 1_000;
                    lines.push(call_begin(id, at, "files.read", Some("path=/tmp/notes")));
                    lines.push(call_end(id, at + 1, true, None));
                }
                write_audit(&fixture, &lines);

                Self {
                    app,
                    token,
                    _fixture: fixture,
                    _txns: txns,
                }
            }

            fn request(&self, query: &str, token: Option<&str>, remote: bool) -> Request<Body> {
                let mut request = Request::builder()
                    .method("GET")
                    .uri(format!("/api/panel/workspace{query}"));
                if let Some(token) = token {
                    request = request.header(PANEL_TOKEN_HEADER, token);
                }
                let mut request = request.body(Body::empty()).expect("the request builds");
                if remote {
                    request
                        .extensions_mut()
                        .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 10], 23_456))));
                    request
                } else {
                    loopback(request)
                }
            }

            async fn get(&self, query: &str) -> (StatusCode, Value) {
                send(
                    self.app.clone(),
                    self.request(query, Some(&self.token), false),
                )
                .await
            }
        }

        fn loopback(mut request: Request<Body>) -> Request<Body> {
            request
                .extensions_mut()
                .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 23_456))));
            request
        }

        #[tokio::test]
        async fn panel_workspace_api_requires_panel_token_and_loopback_peer() {
            let fixture = WorkspaceApiFixture::new("panel-workspace-api-auth").await;

            let (status, value) = send(fixture.app.clone(), fixture.request("", None, false)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{value}");
            assert_eq!(value["error"], "unauthorized");

            let (status, value) = send(
                fixture.app.clone(),
                fixture.request("", Some(&fixture.token), true),
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{value}");
            assert_eq!(value["error"], "loopback_only");
        }

        #[tokio::test]
        async fn panel_workspace_api_default_response_is_bounded_and_complete() {
            let fixture = WorkspaceApiFixture::new("panel-workspace-api-default").await;

            let (status, value) = fixture.get("").await;
            assert_eq!(status, StatusCode::OK, "{value}");
            let events = value["events"].as_array().expect("workspace events");
            assert_eq!(events.len(), 50, "the default window is capped: {value}");
            assert_eq!(value["schema_version"], 1);
            let source_boot = events[0]["source_boot"]
                .as_str()
                .expect("every workspace event names its source boot");
            assert!(!source_boot.is_empty(), "source boot is present: {value}");
            for event in events {
                assert_eq!(event["source_boot"], source_boot);
                assert_eq!(
                    event["key"],
                    format!("{source_boot}:{}", event["id"].as_u64().unwrap())
                );
            }
            assert!(value.get("panel_token").is_none());
            assert!(
                value["sessions"].is_array(),
                "sessions are present: {value}"
            );
            assert_eq!(value["counts"]["calls"], 55);
            assert_eq!(value["truncated"], true);
            assert_eq!(value["audit_unreadable"], false);
        }

        #[tokio::test]
        async fn panel_workspace_api_clamps_requested_limits() {
            let fixture = WorkspaceApiFixture::new("panel-workspace-api-limits").await;

            let (status, value) = fixture.get("?session=session-a&limit=999").await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(
                value["events"].as_array().expect("workspace events").len(),
                50
            );
            assert_eq!(value["counts"]["calls"], 55);
            assert_eq!(value["truncated"], true);

            let (status, value) = fixture.get("?session=session-a&limit=0").await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(
                value["events"].as_array().expect("workspace events").len(),
                1
            );
            assert_eq!(value["counts"]["calls"], 55);
            assert_eq!(value["truncated"], true);
        }

        #[tokio::test]
        async fn panel_workspace_api_unknown_session_is_explicitly_missing() {
            let fixture = WorkspaceApiFixture::new("panel-workspace-api-missing").await;

            let (status, value) = fixture.get("?session=unknown").await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(value["missing_session"], true);
            assert_eq!(value["selected_session"], Value::Null);
            assert!(value["events"]
                .as_array()
                .expect("workspace events")
                .is_empty());
        }

        #[tokio::test]
        async fn panel_workspace_api_machine_view_excludes_session_work() {
            let fixture = WorkspaceApiFixture::new("panel-workspace-api-machine").await;

            let (status, value) = fixture.get("?session=machine").await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(value["machine_work"], true);
            assert_eq!(value["selected_session"], Value::Null);
            assert_eq!(value["missing_session"], false);
            let events = value["events"].as_array().expect("workspace events");
            assert_eq!(events.len(), 2);
            assert!(events.iter().all(|event| event["session"].is_null()));
            assert_eq!(value["counts"]["calls"], 2);
        }
    }

    mod panel_ops_api {
        use super::*;

        /// The Operations view reads the same audit and transaction facts as the workspace API. One
        /// fixture per test keeps its own store, registry and boot token.
        struct OpsApiFixture {
            app: Router,
            token: String,
            work: String,
            _fixture: Fixture,
            _txns: Arc<crate::txns::TxnRegistry>,
        }

        impl OpsApiFixture {
            async fn new(label: &str) -> Self {
                let fixture = fixture(label, None);
                fixture.store.save(&fixture.store.initial()).unwrap();
                let (app, txns) = fixture.app_and_txns();
                let session_txn = txns
                    .begin(
                        Holder::install(),
                        "terminal work",
                        Some(SessionRef::new("session-a")),
                        None,
                        now_ms(),
                    )
                    .expect("the ops fixture has transaction capacity");
                let work_txn = txns
                    .begin(Holder::install(), "browser-only work", None, None, now_ms())
                    .expect("the ops fixture has transaction capacity");
                let work = txns
                    .get(work_txn.id())
                    .unwrap()
                    .work_session()
                    .unwrap()
                    .as_str()
                    .to_owned();

                let mut lines = Vec::new();
                let mut session_row = |id, at, tool, ok, outcome: &str| {
                    let mut line = call_begin(id, at, tool, None);
                    line["txn"] = json!(session_txn.id().as_str());
                    lines.push(line);
                    lines.push(call_end(id, at + 1, ok, None));
                    let _ = outcome;
                };
                session_row(1, 1_700_000_000_000, "runs.exec", true, "exit 0");
                session_row(2, 1_700_000_001_000, "monitor.probe", false, "failed");
                session_row(8, 1_700_000_007_000, "browser.open", true, "opened");

                let mut work_row = |id, at, tool, decision, ok| {
                    let mut line = call_begin(id, at, tool, None);
                    line["txn"] = json!(work_txn.id().as_str());
                    line["decision"] = json!(decision);
                    lines.push(line);
                    lines.push(call_end(id, at + 1, ok, None));
                };
                work_row(3, 1_700_000_002_000, "forward.add", "deny", false);
                work_row(4, 1_700_000_003_000, "state.get", "allow", true);

                let mut capture = call_begin(5, 1_700_000_004_000, "screen.capture", None);
                capture["decision"] = json!("deny");
                lines.push(capture);
                lines.push(call_end(5, 1_700_000_004_001, false, None));
                lines.push(call_begin(6, 1_700_000_005_000, "runs.list", None));
                lines.push(call_end(6, 1_700_000_005_001, true, None));
                lines.push(call_begin(7, 1_700_000_006_000, "terminal.write", None));
                lines.push(call_end(7, 1_700_000_006_001, true, None));
                write_audit(&fixture, &lines);

                let token = boot_token(app.clone()).await;

                Self {
                    app,
                    token,
                    work,
                    _fixture: fixture,
                    _txns: txns,
                }
            }

            fn request(&self, query: &str, token: Option<&str>, remote: bool) -> Request<Body> {
                let mut request = Request::builder()
                    .method("GET")
                    .uri(format!("/api/panel/ops{query}"));
                if let Some(token) = token {
                    request = request.header(PANEL_TOKEN_HEADER, token);
                }
                let mut request = request.body(Body::empty()).expect("the request builds");
                if remote {
                    request
                        .extensions_mut()
                        .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 10], 23_456))));
                } else {
                    request = loopback(request);
                }
                request
            }

            async fn get(&self, query: &str) -> (StatusCode, Value) {
                let response = send_raw(
                    self.app.clone(),
                    self.request(query, Some(&self.token), false),
                )
                .await;
                (
                    response.0,
                    serde_json::from_str(&response.1).unwrap_or(Value::Null),
                )
            }
        }

        fn loopback(mut request: Request<Body>) -> Request<Body> {
            request
                .extensions_mut()
                .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 23_456))));
            request
        }

        #[tokio::test]
        async fn panel_ops_api_requires_panel_token_and_loopback_peer() {
            let fixture = OpsApiFixture::new("panel-ops-api-auth").await;

            for token in [None, Some("a-wrong-token")] {
                let response = send_raw(
                    fixture.app.clone(),
                    fixture.request("?session=machine", token, false),
                )
                .await;
                assert_eq!(response.0, StatusCode::FORBIDDEN, "{}", response.1);
                let value = serde_json::from_str::<Value>(&response.1).unwrap();
                assert_eq!(value["error"], "unauthorized");
            }

            let response = send_raw(
                fixture.app.clone(),
                fixture.request("?session=machine", Some(&fixture.token), true),
            )
            .await;
            assert_eq!(response.0, StatusCode::FORBIDDEN, "{}", response.1);
            let value = serde_json::from_str::<Value>(&response.1).unwrap();
            assert_eq!(value["error"], "loopback_only");
        }

        #[tokio::test]
        async fn panel_ops_api_selects_only_the_requested_sessions_operations() {
            let fixture = OpsApiFixture::new("panel-ops-api-session").await;

            let (status, value) = fixture.get("?session=session-a").await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(value["schema_version"], 1);
            assert_eq!(value["session"], "session-a");
            assert_eq!(value["machine_work"], false);
            assert_eq!(value["missing_session"], false);
            let rows = value["operations"].as_array().expect("operation rows");
            assert_eq!(rows.len(), 2, "{value}");
            assert_eq!(rows[0]["tool"], "monitor.probe");
            assert_eq!(rows[0]["summary"], "Probed an endpoint");
            assert_eq!(rows[0]["status"], "failed");
            assert_eq!(rows[1]["tool"], "runs.exec");
            for row in rows {
                assert_eq!(row["session"], "session-a");
            }
            assert!(value.to_string().find(&fixture.token).is_none());
        }

        #[tokio::test]
        async fn panel_ops_api_machine_returns_only_unattributed_operations() {
            let fixture = OpsApiFixture::new("panel-ops-api-machine").await;

            let (status, value) = fixture.get("?session=machine").await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(value["machine_work"], true);
            assert_eq!(value["session"], Value::Null);
            let rows = value["operations"].as_array().expect("operation rows");
            assert_eq!(rows.len(), 2, "{value}");
            assert_eq!(
                rows[0]["tool"], "runs.list",
                "newest-first across the filtered window"
            );
            assert_eq!(rows[1]["tool"], "screen.capture");
            assert_eq!(rows[1]["status"], "refused");
            for row in rows {
                assert_eq!(row["session"], Value::Null, "{row}");
            }
        }

        #[tokio::test]
        async fn panel_ops_api_work_session_keeps_its_own_operations() {
            let fixture = OpsApiFixture::new("panel-ops-api-work").await;

            let (status, value) = fixture.get(&format!("?session={}", fixture.work)).await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(value["session"], fixture.work);
            let rows = value["operations"].as_array().expect("operation rows");
            assert_eq!(rows.len(), 2, "{value}");
            assert_eq!(rows[0]["tool"], "state.get");
            assert_eq!(rows[0]["status"], "ok");
            assert_eq!(rows[1]["tool"], "forward.add");
            assert_eq!(rows[1]["status"], "refused");
            for row in rows {
                assert_eq!(row["session"], fixture.work);
            }
        }

        #[tokio::test]
        async fn panel_ops_api_unknown_session_is_explicit_with_no_rows() {
            let fixture = OpsApiFixture::new("panel-ops-api-missing").await;

            let (status, value) = fixture.get("?session=work-deadbeef-999").await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(value["missing_session"], true);
            assert_eq!(value["session"], Value::Null);
            assert_eq!(
                value["operations"]
                    .as_array()
                    .expect("operation rows")
                    .len(),
                0
            );
        }

        #[tokio::test]
        async fn panel_ops_api_clamps_the_limit_to_one_through_fifty() {
            let fixture = OpsApiFixture::new("panel-ops-api-limit").await;

            let (status, value) = fixture.get("?session=machine&limit=0").await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(
                value["operations"]
                    .as_array()
                    .expect("operation rows")
                    .len(),
                1
            );

            let (status, value) = fixture.get("?session=machine&limit=999").await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert!(
                value["operations"]
                    .as_array()
                    .expect("operation rows")
                    .len()
                    <= 50
            );
        }

        #[tokio::test]
        async fn panel_ops_api_refuses_unknown_and_duplicate_parameters() {
            let fixture = OpsApiFixture::new("panel-ops-api-query").await;

            for query in [
                "?session=machine&root=workspace",
                "?session=machine&session=session-a",
                "?session=machine&limit=oops",
                "?session=machine&limit=1&limit=2",
            ] {
                let (status, value) = fixture.get(query).await;
                assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {value}");
                assert_eq!(value["error"], "bad_query", "{query}");
            }
            assert_eq!(
                panel_ops_query(Some("session=machine&limit=2")),
                Ok((Some("machine".to_owned()), Some(2)))
            );
        }
    }

    pub(crate) fn get(uri: &str, bearer: Option<&str>) -> Request<Body> {
        let mut request = Request::builder().method("GET").uri(uri);
        if let Some(token) = bearer {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        request.body(Body::empty()).expect("the request builds")
    }

    fn post(uri: &str, bearer: Option<&str>, body: Value) -> Request<Body> {
        let mut request = Request::builder()
            .method("POST")
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(token) = bearer {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        request
            .body(Body::from(body.to_string()))
            .expect("the request builds")
    }

    #[tokio::test]
    async fn the_helper_registers_only_with_this_boots_token() {
        let fixture = fixture("helper-registration", None);
        let helper = Arc::new(crate::helper::Helper::with_token("c".repeat(64)));
        let app = fixture.app_with_helper(helper.clone());
        let registration = json!({ "port": 40001, "pid": 1 });

        // No token, and a token from another boot: both are just unauthenticated callers.
        let (status, _) = send(app.clone(), post("/helper", None, registration.clone())).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = send(
            app.clone(),
            post("/helper", Some(&"d".repeat(64)), registration.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(helper.port(), None);

        // This boot's token registers the port and nothing else.
        let (status, _) = send(app, post("/helper", Some(&"c".repeat(64)), registration)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(helper.port(), Some(40001));
    }

    #[tokio::test]
    async fn without_a_helper_identity_the_registration_route_is_absent() {
        let fixture = fixture("helper-absent", None);
        let (status, _) = send(
            fixture.app(),
            post("/helper", None, json!({ "port": 40001, "pid": 1 })),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    pub(crate) async fn send(app: Router, request: Request<Body>) -> (StatusCode, Value) {
        let response = app.oneshot(request).await.expect("the router answers");
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("the body is readable");
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).expect("the body is JSON")
        };
        (status, value)
    }

    /// Send a request whose rejection body is axum's plain text, not this API's JSON error shape.
    pub(crate) async fn send_raw(app: Router, request: Request<Body>) -> (StatusCode, String) {
        let response = app.oneshot(request).await.expect("the router answers");
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("the body is readable");
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    /// This boot's panel token, through the production path the React page uses: mint a
    /// single-use bootstrap ticket over loopback and redeem it once. The page that used to carry
    /// the token in its meta tag retired (panel-retirement S4).
    pub(crate) async fn boot_token(app: Router) -> String {
        let loopback = || ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 23456)));
        let mut request = get("/api/panel/bootstrap", None);
        request.extensions_mut().insert(loopback());
        request.headers_mut().insert(
            header::HOST,
            header::HeaderValue::from_static("127.0.0.1:7737"),
        );
        let (status, minted) = send(app.clone(), request).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the bootstrap ticket mints: {minted}"
        );
        let ticket = minted["ticket"]
            .as_str()
            .expect("the ticket is a string")
            .to_owned();

        let mut request = post(
            "/api/panel/bootstrap/redeem",
            None,
            json!({ "ticket": ticket }),
        );
        request.extensions_mut().insert(loopback());
        request.headers_mut().insert(
            header::HOST,
            header::HeaderValue::from_static("127.0.0.1:7737"),
        );
        let (status, redeemed) = send(app, request).await;
        assert_eq!(status, StatusCode::OK, "the ticket redeems: {redeemed}");
        redeemed["panel_token"]
            .as_str()
            .expect("the redeem answers this boot's panel token")
            .to_owned()
    }

    // ---- C1/L3033: the device-hosted console page under `/console-app` ----

    /// The env gate is read when the router is built; the tests that flip it hold this async lock
    /// for the whole window (built router and requests alike), like the ops-stream gate's lock.
    static CONSOLE_PAGE_ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    struct ConsolePageEnvGuard;

    impl Drop for ConsolePageEnvGuard {
        fn drop(&mut self) {
            std::env::remove_var("SUMMRISE_DEVICE_CONSOLE_PAGE");
        }
    }

    #[test]
    fn device_console_page_is_on_unless_killed_by_0_or_off() {
        // Default-on (panel-retirement S1): unset serves the page, as does `1` and every
        // value that is not an exact kill value.
        for value in [
            None,
            Some(""),
            Some("1"),
            Some("ON"),
            Some("true"),
            Some("banana"),
        ] {
            assert!(
                device_console_page_enabled_for(value),
                "{value:?} must serve the device-local console page by default"
            );
        }
        // The kill-switch is exactly `0` or `off`, case-insensitive and untrimmed.
        for value in [Some("0"), Some("off"), Some("OFF"), Some("Off")] {
            assert!(
                !device_console_page_enabled_for(value),
                "{value:?} is the kill-switch and must keep the flag-off route table"
            );
        }
        assert!(device_console_page_enabled_for(Some(" 0")));
        assert!(device_console_page_enabled_for(Some("off ")));
    }

    /// One oneshot GET returning status, headers and the whole body: the embedded page is larger
    /// than `send_raw`'s 1 MiB cap, so this read is unbounded like the door tests' reads.
    async fn get_path(app: Router, path: &str) -> (StatusCode, HeaderMap, String) {
        let response = app
            .oneshot(get(path, None))
            .await
            .expect("the router answers");
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("the body is readable");
        (
            status,
            headers,
            String::from_utf8_lossy(&bytes).into_owned(),
        )
    }

    /// The `console-version` meta content the served page carries, extracted the way the page's
    /// own script reads it.
    fn console_version_meta(body: &str) -> Option<String> {
        const OPEN: &str = r#"<meta name="console-version" content=""#;
        let start = body.find(OPEN)? + OPEN.len();
        let rest = &body[start..];
        let end = rest.find('"')?;
        Some(rest[..end].to_owned())
    }

    /// **C1, INVERTED BY PANEL-RETIREMENT S1: THE LOOPBACK SURFACE SERVES THE CONSOLE PAGE
    /// BY DEFAULT.** Unset (and `=1`) mounts the console-page static router at `/console-app`:
    /// the bare prefix and `/app` answer the stamped page, the trailing slash redirects to the
    /// bare prefix (axum's nest matches the bare prefix for the inner `/`), and there is no
    /// `/events` (the static router owns no page source). Only the kill values `0`/`off`
    /// construct nothing, and the panel page routes keep refusing non-loopback peers either way.
    ///
    /// The stamped value is this fixture's release version, except that the stamp is a
    /// process-wide one-time claim (`summrise-console-page`'s `PAGE_VERSION`): in a full-suite
    /// run an entry-door fixture that built a `StaticPage` first has already stamped its empty
    /// version, and a later construction is a no-op by that crate's contract. A run filtered to
    /// this test stamps exactly the fixture version asserted below.
    #[tokio::test]
    async fn the_console_page_mounts_at_console_app_by_default_and_killed_by_0() {
        let _guard = CONSOLE_PAGE_ENV_LOCK.lock().await;
        let _env = ConsolePageEnvGuard;

        std::env::set_var("SUMMRISE_DEVICE_CONSOLE_PAGE", "1");
        let fixture = fixture_with_release("console-app-on", None, Some("9.9.9-l3033"), None, None);
        let app_on = fixture.app();

        let (status, _headers, body) = get_path(app_on.clone(), "/console-app").await;
        assert_eq!(status, StatusCode::OK, "flag on: GET /console-app");
        let stamped =
            console_version_meta(&body).expect("the served page carries its version meta");
        assert_ne!(
            stamped, "__CONSOLE_VERSION__",
            "the served meta is stamped, not the build placeholder: {stamped}"
        );
        assert!(
            stamped == "9.9.9-l3033" || stamped.is_empty() || stamped == "0.1.0",
            "the stamped version is this release's, the empty stamp an earlier \
             entry-door fixture claimed first, or the workspace stamp a full-suite \
             fixture claimed first in this process: {stamped:?}"
        );
        assert!(
            !body.contains(r#"name="summrise-panel""#),
            "the static page carries no panel token meta tag"
        );

        let (status, _, app_body) = get_path(app_on.clone(), "/console-app/app").await;
        assert_eq!(status, StatusCode::OK, "flag on: GET /console-app/app");
        assert_eq!(
            console_version_meta(&app_body).as_deref(),
            Some(stamped.as_str()),
            "/app serves the same stamped page"
        );

        let (status, headers, _) = get_path(app_on.clone(), "/console-app/").await;
        assert_eq!(
            status,
            StatusCode::PERMANENT_REDIRECT,
            "flag on: GET /console-app/ redirects to the bare prefix"
        );
        assert_eq!(
            headers
                .get(header::LOCATION)
                .and_then(|value| value.to_str().ok()),
            Some("/console-app")
        );

        let (status, _, _) = get_path(app_on.clone(), "/console-app/events").await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "the static router owns no /events stream"
        );

        // S3 root flip: with the page enabled `/` serves the same stamped React page.
        let (status, _, root_body) = get_path(app_on.clone(), "/").await;
        assert_eq!(
            status,
            StatusCode::OK,
            "flag on: GET / serves the React page"
        );
        assert_eq!(
            console_version_meta(&root_body).as_deref(),
            Some(stamped.as_str()),
            "the root page is the same stamped page as /console-app"
        );
        assert!(
            !root_body.contains(r#"name="summrise-panel""#),
            "the root React page carries no panel token meta tag"
        );

        // Default-on (S1) and root-flipped (S3): with the variable unset `/` and
        // `/console-app` both serve the React page.
        std::env::remove_var("SUMMRISE_DEVICE_CONSOLE_PAGE");
        let app_default = fixture.app();
        let (status, _, _) = get_path(app_default.clone(), "/console-app").await;
        assert_eq!(
            status,
            StatusCode::OK,
            "flag unset (default): GET /console-app"
        );
        let (status, _, _) = get_path(app_default.clone(), "/").await;
        assert_eq!(
            status,
            StatusCode::OK,
            "flag unset (default): GET / is the React page"
        );

        // Non-loopback behaviour is unchanged by the flip: a loopback-gated panel read still
        // refuses a remote peer even though the console page now mounts by default.
        let remote = Request::builder()
            .method("GET")
            .uri("/api/panel")
            .body(Body::empty())
            .unwrap();
        let mut remote = remote;
        remote
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([198, 51, 100, 7], 23456))));
        let (status, raw) = send_raw(app_default.clone(), remote).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "remote peer still refused by the loopback-gated panel read: {raw}"
        );

        // The kill-switch: exactly `0` (or `off`) constructs nothing. The page it used to
        // restore retired with the panel document (panel-retirement S4), so the root is 404
        // under the switch; the flag itself leaves in the next release slice (S5).
        std::env::set_var("SUMMRISE_DEVICE_CONSOLE_PAGE", "0");
        let app_off = fixture.app();
        for path in ["/console-app", "/console-app/app", "/"] {
            let (status, _, _) = get_path(app_off.clone(), path).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "kill-switch 0: GET {path}");
        }
    }

    fn authorize_body(tool: &str) -> Value {
        json!({ "tool": tool })
    }

    #[test]
    fn the_listening_address_is_loopback_only() {
        let address = loopback_addr(18_080);

        assert_eq!(address.ip(), std::net::IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(address.port(), 18_080);
        assert!(
            !address.ip().is_unspecified(),
            "a device API must never listen on 0.0.0.0"
        );
    }

    #[tokio::test]
    async fn the_devices_own_listener_binds_loopback() {
        let token = token_hex();
        let fixture = fixture("http-own-listener-loopback", Some(&token));

        let listener = bind(&fixture.config)
            .await
            .expect("the device binds its own port");
        let address = listener
            .local_addr()
            .expect("a bound listener has an address");

        assert!(
            address.ip().is_loopback(),
            "the device's own TCP surface is loopback, never a wildcard: {address}"
        );
        assert_eq!(
            address.ip(),
            std::net::IpAddr::V4(Ipv4Addr::LOCALHOST),
            "the loopback interface is 127.0.0.1: {address}"
        );
        assert_ne!(
            address.port(),
            0,
            "the OS assigned the ephemeral port: {address}"
        );
    }

    #[test]
    fn a_token_file_is_32_hex_bytes_with_a_tolerated_newline() {
        assert_eq!(parse_token_file(token_hex().as_bytes()), Some(TOKEN));
        assert_eq!(
            parse_token_file(format!("{}\r\n", token_hex()).as_bytes()),
            Some(TOKEN),
            "a trailing newline is how editors and installers leave the file"
        );
        assert_eq!(
            parse_token_file(token_hex().to_uppercase().as_bytes()),
            Some(TOKEN),
            "hex decoding is case-insensitive"
        );

        assert_eq!(parse_token_file(b""), None);
        assert_eq!(parse_token_file(b"abc"), None);
        assert_eq!(parse_token_file(&[b'g'; 64]), None);
        assert_eq!(parse_token_file(&[0xff; 64]), None, "not UTF-8");
    }

    #[test]
    fn a_decision_is_rendered_as_the_wire_document() {
        let allow = serde_json::to_value(DecisionDto::from(Decision::Allow))
            .expect("a decision serializes");
        assert_eq!(allow, json!({ "decision": "allow" }));

        let ask = serde_json::to_value(DecisionDto::from(Decision::Ask {
            prompt: "'terminal.create' is destructive and needs approval".to_owned(),
        }))
        .expect("a decision serializes");
        assert_eq!(
            ask,
            json!({
                "decision": "ask",
                "prompt": "'terminal.create' is destructive and needs approval"
            })
        );

        let deny = serde_json::to_value(DecisionDto::from(Decision::Deny {
            reason: DenyReason::NoGrant,
        }))
        .expect("a decision serializes");
        assert_eq!(deny["decision"], "deny");
        assert_eq!(deny["reason"]["kind"], "no_grant");

        let cases = [
            (DenyReason::Anonymous, "anonymous"),
            (DenyReason::DefaultDeny, "default_deny"),
            (
                DenyReason::GrantExpired {
                    expires_at_ms: 1,
                    now_ms: 2,
                },
                "grant_expired",
            ),
            (
                DenyReason::ToolNotCovered {
                    tool: "files.write".to_owned(),
                },
                "tool_not_covered",
            ),
        ];
        for (reason, kind) in cases {
            let value = serde_json::to_value(DecisionDto::from(Decision::Deny { reason }))
                .expect("a decision serializes");
            assert_eq!(value["reason"]["kind"], kind);
        }
    }

    #[test]
    fn the_comparison_does_not_stop_at_the_first_different_byte() {
        // A wrong token must fail; a correct one must pass. The timing property itself is asserted
        // by the implementation (one branch at the end), not by a clock in a test.
        assert!(constant_time_eq(&TOKEN, &TOKEN));
        assert!(!constant_time_eq(&TOKEN, &[0x00; 32]));
        assert!(!constant_time_eq(&TOKEN, &[0x5a; 31]));
        assert!(!constant_time_eq(&TOKEN, &[]));
        assert!(constant_time_eq(&[], &[]));
    }

    #[tokio::test]
    async fn the_server_binds_the_loopback_interface() {
        let fixture = fixture("bind", None);

        let listener = bind(&fixture.config).await.expect("the port is bindable");
        let address = listener
            .local_addr()
            .expect("the bound address is readable");

        assert_eq!(
            address.ip(),
            std::net::IpAddr::V4(Ipv4Addr::LOCALHOST),
            "the device API binds 127.0.0.1, never a network interface: {address}"
        );
    }

    #[tokio::test]
    async fn health_answers_without_a_token_file() {
        let fixture = fixture("health", None);

        let (status, body) = send(fixture.app(), get("/api/health", None)).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["status"], "ok");
        assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(
            body["channel"], "stable",
            "a standalone start opted into nothing, so it follows stable"
        );
        assert_eq!(
            body["pid"].as_u64(),
            Some(u64::from(std::process::id())),
            "health names the process the operator would restart"
        );
    }

    #[tokio::test]
    async fn health_carries_the_browse_field_without_failing() {
        let fixture = fixture("health-browse-field", None);

        let (status, body) = send(fixture.app(), get("/api/health", None)).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["status"], "ok");
        let browse = &body["browse"];
        assert!(browse.is_object(), "browse is an object, not a string");
        for field in [
            "mode",
            "state",
            "pid",
            "rss_mb",
            "contexts",
            "pages",
            "last_error",
        ] {
            assert!(
                browse.get(field).is_some(),
                "the browse health shape names `{field}`"
            );
        }
        assert!(browse["mode"].is_string());
        assert!(browse["state"].is_string());
        assert!(browse["contexts"].is_u64());
        assert!(browse["pages"].is_u64());
        // `pid`, `rss_mb` and `last_error` are nullable: an unreachable broker reports nulls and a
        // reason instead of making this endpoint fail.
        assert!(browse["pid"].is_null() || browse["pid"].is_u64());
        assert!(browse["rss_mb"].is_null() || browse["rss_mb"].is_f64());
        assert!(browse["last_error"].is_null() || browse["last_error"].is_string());
    }

    #[tokio::test]
    async fn health_and_status_expose_only_working_transaction_capacity() {
        let fixture = fixture("health-txn-capacity", None);
        let (app, txns) = fixture.app_and_txns();
        txns.begin(
            Holder::install(),
            "purpose must stay private",
            Some(SessionRef::new("session-must-stay-private")),
            None,
            now_ms(),
        )
        .expect("the fixture has capacity");

        for path in ["/api/health", "/api/status"] {
            let (status, body) = send(app.clone(), get(path, None)).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(body["txns_working"], 1, "{path}: {body}");
            assert_eq!(body["txns_max"], summrise_core::MAX_OPEN_TXNS);
            for private in ["purpose", "session", "author", "by", "txns"] {
                assert!(
                    body.get(private).is_none(),
                    "{path} leaks {private}: {body}"
                );
            }
            assert!(!body.to_string().contains("purpose must stay private"));
            assert!(!body.to_string().contains("session-must-stay-private"));
        }
    }

    #[tokio::test]
    async fn health_reports_the_release_version_not_the_crate_version() {
        let fixture = fixture_with_release(
            "health-release",
            None,
            Some("9.9.9"),
            Some("b1946ac92492d2347c6235b4d2611184"),
            None,
        );
        assert_ne!(env!("CARGO_PKG_VERSION"), "9.9.9");

        let (status, body) = send(fixture.app(), get("/api/health", None)).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body["version"], "9.9.9",
            "health names the release the launcher started, not this build's compile time: {body}"
        );
    }

    #[tokio::test]
    async fn health_reports_the_channel_the_sidecar_named() {
        let fixture = fixture_with_release(
            "health-channel",
            None,
            Some("9.9.9"),
            Some("b1946ac92492d2347c6235b4d2611184"),
            Some(Channel::Canary),
        );

        let (status, body) = send(fixture.app(), get("/api/health", None)).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body["channel"], "canary",
            "a canary build must not be labelled stable by health either: {body}"
        );
    }

    #[tokio::test]
    async fn state_follows_the_release_flags() {
        let fixture = fixture_with_release(
            "state-release",
            Some(&token_hex()),
            Some("9.9.9"),
            Some("b1946ac92492d2347c6235b4d2611184"),
            Some(Channel::Canary),
        );
        crate::serve::ensure_state(&fixture.store, true, 1_794_045_000_000)
            .expect("startup writes the release facts");

        let (status, body) = send(fixture.app(), get("/api/state", Some(&token_hex()))).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["install"]["version"], "9.9.9");
        assert_eq!(
            body["install"]["channel"], "canary",
            "the state document records the channel the launcher booted: {body}"
        );
        assert_eq!(body["baseline"]["version"], "9.9.9");
        assert_eq!(
            body["baseline"]["sha256"],
            "b1946ac92492d2347c6235b4d2611184"
        );
        assert_eq!(body["lastVerdict"]["detail"], "started 9.9.9");
    }

    #[tokio::test]
    async fn state_without_a_token_is_401() {
        let fixture = fixture("state-no-token", None);

        let (status, body) = send(fixture.app(), get("/api/state", None)).await;

        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body, json!({ "error": "unauthorized" }));
    }

    #[tokio::test]
    async fn state_with_a_wrong_token_is_401() {
        let fixture = fixture("state-wrong-token", Some(&token_hex()));
        let wrong = "00".repeat(32);

        let (status, body) = send(fixture.app(), get("/api/state", Some(&wrong))).await;

        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body, json!({ "error": "unauthorized" }));
    }

    #[tokio::test]
    async fn state_with_a_malformed_bearer_token_is_401() {
        let fixture = fixture("state-malformed-token", Some(&token_hex()));

        for presented in ["not-hex", &"5a".repeat(31), ""] {
            let (status, _) = send(fixture.app(), get("/api/state", Some(presented))).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "'{presented}'");
        }
    }

    #[tokio::test]
    async fn state_with_the_install_token_returns_the_saved_document() {
        let fixture = fixture("state-ok", Some(&format!("{}\n", token_hex())));
        let state = fixture.saved_state();

        let (status, body) = send(fixture.app(), get("/api/state", Some(&token_hex()))).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, serde_json::to_value(&state).expect("a state is JSON"));
    }

    #[tokio::test]
    async fn state_with_no_file_yet_returns_the_initial_document() {
        let fixture = fixture("state-absent", Some(&token_hex()));

        let (status, body) = send(fixture.app(), get("/api/state", Some(&token_hex()))).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["schema"], 1);
        assert_eq!(body["install"]["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(body["sessions"], json!([]));
        assert_eq!(body["update"]["phase"], "idle");
    }

    #[tokio::test]
    async fn a_corrupt_state_file_is_a_500_not_a_fresh_document() {
        let fixture = fixture("state-corrupt", Some(&token_hex()));
        fs::write(fixture.store.state_path(), "{ not a document").expect("the fixture is written");

        let (status, body) = send(fixture.app(), get("/api/state", Some(&token_hex()))).await;

        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(body["error"], "state_unavailable");
    }

    /// C2: health is a readiness answer. A device that cannot read its state document cannot record
    /// a session, so it must not answer `ok` to the launcher's probes or to its own watchdog while
    /// `/api/state` reports the same failure.
    #[tokio::test]
    async fn a_corrupt_state_file_at_runtime_makes_health_degraded_and_names_the_state_error() {
        let fixture = fixture("health-degraded", Some(&token_hex()));
        // A clean start first: at startup a torn document is quarantined and rebuilt (see
        // `a_corrupt_state_file_is_quarantined_and_rebuilt`). This tests the other half — the
        // document is corrupted while the device runs, a torn write or a disk that lied — and the
        // API must say so instead of inventing a document.
        crate::serve::ensure_state(&fixture.store, true, 1_794_045_000_000)
            .expect("a clean start writes the document");
        fs::write(fixture.store.state_path(), "{ not a document")
            .expect("the corrupt fixture is written");

        let (status, body) = send(fixture.app(), get("/api/health", None)).await;

        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["status"], "degraded");
        let reason = body["reason"]
            .as_str()
            .unwrap_or_else(|| panic!("degraded health names the failure: {body}"));
        assert!(
            reason.starts_with("state: "),
            "the reason is the state's error: {reason}"
        );
        assert!(
            reason.contains("state file is corrupt"),
            "the reason names the document, not a generic refusal: {reason}"
        );

        let (status, body) = send(fixture.app(), get("/api/state", Some(&token_hex()))).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(body["error"], "state_unavailable");
    }

    /// The answer follows the file: once the operator replaces the corrupt document, health is
    /// `ok` again without a restart. A pinned poison flag would leave the device degraded forever.
    #[tokio::test]
    async fn health_recovers_when_the_state_file_is_replaced_with_a_valid_one() {
        let fixture = fixture("health-recovered", Some(&token_hex()));
        fs::write(fixture.store.state_path(), "{ not a document")
            .expect("the corrupt fixture is written");

        let (status, _) = send(fixture.app(), get("/api/health", None)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);

        let state = fixture.store.initial();
        fixture
            .store
            .save(&state)
            .expect("a valid document replaces the corrupt one");

        let (status, body) = send(fixture.app(), get("/api/health", None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["status"], "ok");
        assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
    }

    // ── /api/status: the document the desktop tray's poll parses ────────────────────────────────────
    //
    // The tray (`device/desktop-electron/src/main.ts:878`) fetches this path every 30 s and hands the
    // raw body to the shell policy's `refreshTrayHealth`. The field names are the policy's, not this
    // file's taste: `release`, `uptime_secs`, `live_sessions` are what its committed wasm reads
    // (`test/shell-policy-wasm.test.mjs` pins the same literal from the JavaScript side).

    #[tokio::test]
    async fn the_status_route_answers_the_lifecycle_document_the_tray_parses() {
        let fixture = fixture("status-tray", Some(&token_hex()));

        // The tray sends the install's bearer when it has one (`authHeaders()`); the route is tokenless
        // like `/api/health`, so a bearer must not change the answer, and its absence must not either.
        let (status, body) = send(fixture.app(), get("/api/status", Some(&token_hex()))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            send(fixture.app(), get("/api/status", None)).await.0,
            StatusCode::OK,
            "a tokenless loopback poll is the tray with no token configured"
        );

        assert_eq!(body["status"], "ok");
        assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(
            body["release"], body["version"],
            "the policy reads `release`"
        );
        assert_eq!(body["channel"], "stable");
        assert_eq!(body["pid"].as_u64(), Some(u64::from(std::process::id())));
        let uptime = body["uptime_secs"]
            .as_u64()
            .expect("a fresh process has an uptime");
        assert!(
            uptime <= 2,
            "no state file means this process started now: {body}"
        );
        assert_eq!(body["live_sessions"], 0);

        let mut keys: Vec<&str> = body
            .as_object()
            .expect("a JSON object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "channel",
                "live_sessions",
                "pid",
                "release",
                "status",
                "txns_max",
                "txns_working",
                "uptime_secs",
                "version"
            ],
            "the tray's policy reads its lifecycle facts plus count-only transaction capacity: {body}"
        );
    }

    #[tokio::test]
    async fn the_status_route_reads_the_start_time_and_sessions_the_state_document_carries() {
        let fixture = fixture("status-facts", None);
        let mut state = fixture.store.load().expect("the fixture state loads");
        let started = chrono::Utc::now() - chrono::Duration::seconds(204);
        state.service.started_at = started.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        for (id, row_state) in [
            ("session-1", SessionState::Attached),
            ("ssh-1", SessionState::Detached),
            ("serial-old", SessionState::Reaped),
            ("pty-old", SessionState::Closed),
        ] {
            state.sessions.push(SessionRow {
                id: id.to_owned(),
                kind: SessionKind::Pty,
                state: row_state,
            });
        }
        fixture.store.save(&state).expect("the fixture state saves");

        let (status, body) = send(fixture.app(), get("/api/status", None)).await;

        assert_eq!(status, StatusCode::OK);
        let uptime = body["uptime_secs"]
            .as_u64()
            .unwrap_or_else(|| panic!("the recorded start is parsed: {body}"));
        assert!(
            (203..=206).contains(&uptime),
            "about 204 s since the recorded start: {body}"
        );
        assert_eq!(
            body["live_sessions"], 2,
            "a reaped or closed row is not a live session: {body}"
        );
    }

    #[tokio::test]
    async fn the_status_route_refuses_when_the_state_document_is_unreadable() {
        let fixture = fixture("status-degraded", Some(&token_hex()));
        crate::serve::ensure_state(&fixture.store, true, 1_794_045_000_000)
            .expect("a clean start writes the document");
        fs::write(fixture.store.state_path(), "{ not a document")
            .expect("the corrupt fixture is written");

        let (status, body) = send(fixture.app(), get("/api/status", None)).await;

        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["status"], "degraded");
        assert!(
            body.get("release").is_none() && body.get("version").is_none(),
            "a refusal must not carry a version the tray would print: {body}"
        );
        let reason = body["reason"].as_str().expect("the failure is named");
        assert!(
            reason.starts_with("state: ") && reason.contains("state file is corrupt"),
            "{reason}"
        );
    }

    #[tokio::test]
    async fn a_status_route_with_an_unreadable_start_time_still_answers_the_rest() {
        let fixture = fixture("status-no-start", None);
        let mut state = fixture.store.load().expect("the fixture state loads");
        state.service.started_at = "not a time".to_owned();
        fixture.store.save(&state).expect("the fixture state saves");

        let (status, body) = send(fixture.app(), get("/api/status", None)).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
        assert!(
            body["uptime_secs"].is_null(),
            "an unreadable start time is omitted, not invented: {body}"
        );
    }

    #[tokio::test]
    async fn authorize_requires_the_install_token() {
        let fixture = fixture("authorize-no-token", Some(&token_hex()));
        let body = authorize_body("terminal.create");

        let (status, response) = send(fixture.app(), post("/api/authorize", None, body)).await;

        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(response, json!({ "error": "unauthorized" }));
    }

    #[tokio::test]
    async fn the_mcp_token_gate_runs_before_the_body_limit() {
        let fixture = fixture("mcp-token-before-limit", Some(&token_hex()));
        let request = Request::builder()
            .method("POST")
            .uri("/mcp")
            .header(header::CONTENT_TYPE, "application/json")
            .header(
                header::CONTENT_LENGTH,
                (crate::mcp::MAX_BODY_BYTES + 1).to_string(),
            )
            .body(Body::empty())
            .expect("the request builds");

        let response = fixture
            .app()
            .oneshot(request)
            .await
            .expect("the router answers");

        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "an unauthenticated oversized body is refused by the token gate, not collected first"
        );
    }

    #[tokio::test]
    async fn authorize_allows_a_known_tool_as_the_owner() {
        let fixture = fixture("authorize-owner", Some(&token_hex()));

        // The registry is the table the device serves, so iterating it is what keeps this test from
        // sampling: a tool added to `CAPABILITIES` is covered the day it is added, and a tool the
        // registry declares but authorize refuses fails here.
        for tool in summrise_core::registry::CAPABILITIES
            .iter()
            .flat_map(|capability| capability.tools)
            .map(|definition| definition.name)
        {
            let (status, response) = send(
                fixture.app(),
                post("/api/authorize", Some(&token_hex()), authorize_body(tool)),
            )
            .await;

            assert_eq!(status, StatusCode::OK, "{tool}");
            assert_eq!(
                response,
                json!({ "decision": "allow" }),
                "the install token is the owner, and rule 1 precedes the destructive question: {tool}"
            );
        }
    }

    #[tokio::test]
    async fn authorize_denies_an_unknown_tool() {
        let fixture = fixture("authorize-unknown", Some(&token_hex()));

        for tool in [
            "",
            "terminal",
            // The pre-release names are not aliases: the tools are terminal.create and friends now.
            "terminal.pty",
            "terminal.pty.create",
            "terminalx.pty",
            "browser.delete",
            "files.delete",
            "shell",
        ] {
            let (status, response) = send(
                fixture.app(),
                post("/api/authorize", Some(&token_hex()), authorize_body(tool)),
            )
            .await;

            assert_eq!(status, StatusCode::OK, "{tool:?}");
            assert_eq!(response["decision"], "deny", "{tool:?}");
            assert_eq!(
                response["reason"]["kind"], "default_deny",
                "{} is not in the device's table: {response}",
                tool
            );
        }
    }

    #[tokio::test]
    async fn authorize_rejects_a_spoofed_owner_or_destructive_or_clock_field() {
        let fixture = fixture("authorize-spoofed", Some(&token_hex()));
        let spoofed = [
            json!({ "tool": "terminal.create", "subject": { "kind": "owner" } }),
            json!({ "tool": "terminal.create", "transport": "relay" }),
            json!({ "tool": "terminal.create", "destructive": false }),
            json!({ "tool": "terminal.create", "approval": "granted" }),
            json!({ "tool": "terminal.create", "now_ms": 1 }),
        ];

        for body in spoofed {
            let (status, text) = send_raw(
                fixture.app(),
                post("/api/authorize", Some(&token_hex()), body.clone()),
            )
            .await;

            assert_eq!(
                status,
                StatusCode::UNPROCESSABLE_ENTITY,
                "the body {body} carries a fact the device establishes, not the caller: {text}"
            );
            assert!(
                text.contains("unknown field"),
                "the deserializer is what rejects {body}: {text}"
            );
        }
    }

    // ---- the panel's enroll form -----------------------------------------------------------

    /// A loopback server that serves a router with `ConnectInfo`, as production does: the panel's
    /// handlers read the peer address, and a oneshot router has no address to report.
    struct PanelServer {
        base_url: String,
        _handle: tokio::task::JoinHandle<()>,
    }

    impl PanelServer {
        async fn start(app: Router) -> PanelServer {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("a loopback listener");
            let address = listener.local_addr().expect("the panel's address");
            let handle = tokio::spawn(async move {
                let _ = axum::serve(
                    listener,
                    app.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .await;
            });
            PanelServer {
                base_url: format!("http://{address}"),
                _handle: handle,
            }
        }
    }

    /// What the mock console has seen, and the tokens it has issued.
    struct ConsoleState {
        tokens: AtomicU64,
        seen: Mutex<Vec<Value>>,
    }

    /// The console's `POST /devices`, as the plan's mock: it echoes the device id the registration
    /// named and issues the next 64-hex token. The signature is `enroll`'s own test; the panel only
    /// has to reach that route through the real enrollment.
    async fn mock_register(
        State(state): State<Arc<ConsoleState>>,
        Json(body): Json<Value>,
    ) -> Json<Value> {
        state
            .seen
            .lock()
            .expect("the console's request list")
            .push(body.clone());
        let token = format!("{:064x}", state.tokens.fetch_add(1, Ordering::SeqCst) + 1);

        Json(json!({ "id": body["id"].clone(), "token": token }))
    }

    struct MockConsole {
        base_url: String,
        state: Arc<ConsoleState>,
        _handle: tokio::task::JoinHandle<()>,
    }

    impl MockConsole {
        async fn start() -> MockConsole {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("a loopback listener");
            let address = listener.local_addr().expect("the console's address");
            let state = Arc::new(ConsoleState {
                tokens: AtomicU64::new(0),
                seen: Mutex::new(Vec::new()),
            });
            let console = Router::new()
                .route("/devices", axum::routing::post(mock_register))
                .with_state(Arc::clone(&state));
            let handle = tokio::spawn(async move {
                let _ = axum::serve(listener, console).await;
            });
            MockConsole {
                base_url: format!("http://{address}"),
                state,
                _handle: handle,
            }
        }

        fn requests(&self) -> Vec<Value> {
            self.state
                .seen
                .lock()
                .expect("the console's request list")
                .clone()
        }

        fn token(&self, index: u64) -> String {
            format!("{:064x}", index + 1)
        }
    }

    fn client() -> reqwest::Client {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .expect("a test HTTP client")
    }

    async fn get_text(client: &reqwest::Client, url: &str) -> (StatusCode, String) {
        let response = client.get(url).send().await.expect("the device answers");
        let status = response.status();
        let text = response.text().await.expect("the answer is text");

        (status, text)
    }

    async fn served_token(client: &reqwest::Client, server: &PanelServer) -> String {
        let response = client
            .get(format!("{}/api/panel/bootstrap", server.base_url))
            .send()
            .await
            .expect("the bootstrap ticket answers");
        assert_eq!(response.status(), StatusCode::OK);
        let minted: Value =
            serde_json::from_str(&response.text().await.expect("the ticket is text"))
                .expect("the ticket is JSON");
        let ticket = minted["ticket"].as_str().expect("a ticket").to_owned();

        let response = client
            .post(format!("{}/api/panel/bootstrap/redeem", server.base_url))
            .header(header::CONTENT_TYPE, "application/json")
            .body(json!({ "ticket": ticket }).to_string())
            .send()
            .await
            .expect("the redeem answers");
        assert_eq!(response.status(), StatusCode::OK);
        let redeemed: Value =
            serde_json::from_str(&response.text().await.expect("the redeem is text"))
                .expect("the redeem is JSON");
        redeemed["panel_token"]
            .as_str()
            .expect("this boot's panel token")
            .to_owned()
    }

    async fn post_enroll(
        client: &reqwest::Client,
        base_url: &str,
        token: Option<&str>,
        body: Value,
    ) -> (StatusCode, Value, String) {
        let mut request = client
            .post(format!("{base_url}/api/enroll"))
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(token) = token {
            request = request.header("x-summrise-panel", token);
        }
        let response = request
            .body(serde_json::to_vec(&body).expect("the request body is JSON"))
            .send()
            .await
            .expect("the device answers");
        let status = response.status();
        let text = response.text().await.expect("the answer is text");
        let answer = serde_json::from_str(&text).unwrap_or(Value::Null);

        (status, answer, text)
    }

    fn post_enroll_request(token: Option<&str>, body: Value) -> Request<Body> {
        let mut request = Request::builder()
            .method("POST")
            .uri("/api/enroll")
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(token) = token {
            request = request.header("x-summrise-panel", token);
        }

        request
            .body(Body::from(body.to_string()))
            .expect("the request builds")
    }

    /// One orphan transaction as the audit writes it: a `txn.begin` row whose end mints the id, then
    /// a call that rides it. No registry record exists, so `txn_facts` answers `retained: false`.
    fn orphan_audit() -> Vec<Value> {
        let at = 1_761_566_400_000u64;
        vec![
            json!({
                "id": 1, "ts_ms": at, "event": "begin", "tool": "txn.begin",
                "decision": "allow", "transport": "panel", "args": "purpose=fix the parser"
            }),
            json!({
                "id": 1, "ts_ms": at + 5, "event": "end", "ok": true,
                "outcome": "started", "transport": "panel", "txn": "txn-gone"
            }),
            json!({
                "id": 2, "ts_ms": at + 1_000, "event": "begin", "tool": "files.read",
                "decision": "allow", "transport": "panel", "txn": "txn-gone"
            }),
            json!({
                "id": 2, "ts_ms": at + 1_100, "event": "end", "ok": true,
                "transport": "panel", "txn": "txn-gone"
            }),
        ]
    }

    #[tokio::test]
    async fn the_panel_terminal_operations_need_the_panel_token_and_work() {
        let fixture = fixture("panel-terminal-ops", None);
        let client = client();
        let server = PanelServer::start(fixture.app()).await;
        let token = served_token(&client, &server).await;

        // Without the token: refused before any session exists.
        let response = client
            .post(format!("{}/api/terminal/create", server.base_url))
            .header("content-type", "application/json")
            .body(json!({ "kind": "pty" }).to_string())
            .send()
            .await
            .expect("the device answers");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        // With it: a pty, a write, a read and a close.
        let response = client
            .post(format!("{}/api/terminal/create", server.base_url))
            .header("x-summrise-panel", &token)
            .header("content-type", "application/json")
            .body(json!({ "kind": "pty" }).to_string())
            .send()
            .await
            .expect("the device answers");
        assert_eq!(response.status(), StatusCode::OK);
        let text = response.text().await.expect("the create answer");
        let created: Value = serde_json::from_str(&text).expect("the create answer is JSON");
        let id = created["id"].as_str().expect("a session id").to_owned();

        // The panel is a door of its own: the session says so, and the panel's own list answers it.
        let response = client
            .get(format!("{}/api/terminal", server.base_url))
            .header(PANEL_TOKEN_HEADER, &token)
            .send()
            .await
            .expect("the device answers");
        let status = response.status();
        let body = response.text().await.expect("the answer is text");
        assert_eq!(status, StatusCode::OK);
        let list: Value = serde_json::from_str(&body).expect("the terminal list is JSON");
        let session = list["sessions"]
            .as_array()
            .and_then(|sessions| sessions.iter().find(|session| session["id"] == id.as_str()))
            .unwrap_or_else(|| panic!("the panel lists the session it opened: {list}"));
        assert_eq!(
            session["holder"],
            json!({ "kind": "panel", "token_id": null }),
            "a session opened at the panel is held by the panel door: {session}"
        );
        assert!(
            session["goal"].is_null(),
            "the panel declares no goal when it opens a session: {session}"
        );

        for (method, path, body) in [
            (
                "write",
                format!("/api/terminal/{id}/write"),
                Some(json!({ "data": "exit\n" })),
            ),
            ("read", format!("/api/terminal/{id}/read?cursor=0"), None),
            (
                "close",
                format!("/api/terminal/{id}/close"),
                Some(json!({})),
            ),
        ] {
            let request = if method == "read" {
                client.get(format!("{}{path}", server.base_url))
            } else {
                client.post(format!("{}{path}", server.base_url))
            };
            let request = match body {
                Some(body) => request
                    .header("content-type", "application/json")
                    .body(body.to_string()),
                None => request,
            };
            let response = request
                .header("x-summrise-panel", &token)
                .send()
                .await
                .expect("the device answers");
            assert_eq!(response.status(), StatusCode::OK, "{method} {path}");
        }

        // The panel's terminal operations are audited like an MCP call: a session opened at the
        // device's own page must be findable in events.jsonl, or the log answers "what ran here"
        // with everything except what the person standing at the machine did.
        let lines: Vec<Value> = std::fs::read_to_string(fixture.config.data.join("events.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
            .collect();
        let panel_ops: Vec<&Value> = lines
            .iter()
            .filter(|line| {
                line["transport"] == "panel"
                    && line["decision"] == "allow"
                    && line["tool"]
                        .as_str()
                        .is_some_and(|tool| tool.starts_with("terminal."))
            })
            .collect();
        assert_eq!(
            panel_ops.len(),
            4,
            "create, write, read and close each wrote their authorization line: {lines:?}"
        );
        // Creating the session is the Bootstrap call: it has no transaction because it is what
        // makes one possible. Write and read commit their own records; close aborts the
        // session-bound record as part of terminal cleanup.
        assert!(
            panel_ops[0]["txn"].is_null() && panel_ops[0]["bootstrap"] == true,
            "the create is the Bootstrap call: {lines:?}"
        );
        let mut endings = 0;
        for line in &panel_ops[1..] {
            let txn = line["txn"]
                .as_str()
                .unwrap_or_else(|| panic!("a panel operation names its transaction: {lines:?}"));
            let close = line["tool"] == "terminal.close";
            let ending_tool = if close { "txn.abort" } else { "txn.commit" };
            let begin = lines
                .iter()
                .find(|other| {
                    other["tool"] == ending_tool
                        && other["txn"] == json!(txn)
                        && other["event"] == "begin"
                })
                .unwrap_or_else(|| {
                    panic!("the request that opened {txn} also recorded its ending: {lines:?}")
                });
            let ending = lines
                .iter()
                .find(|end| end["event"] == "end" && end["id"] == begin["id"])
                .unwrap_or_else(|| panic!("the ending has an end row: {lines:?}"));
            if close {
                assert_eq!(ending["outcome"], "aborted", "{ending}");
                assert_eq!(
                    begin["args"], "reason=the terminal session closed",
                    "{begin}"
                );
            } else {
                assert_eq!(ending["outcome"], "committed", "{ending}");
            }
            endings += 1;
        }
        assert_eq!(
            endings, 3,
            "write, read and close each ended their own record"
        );
        assert_eq!(panel_ops[0]["tool"], "terminal.create", "{lines:?}");
        assert_eq!(panel_ops[1]["tool"], "terminal.write", "{lines:?}");
        assert_eq!(panel_ops[2]["tool"], "terminal.read", "{lines:?}");
        assert_eq!(panel_ops[3]["tool"], "terminal.close", "{lines:?}");
        assert!(
            lines.iter().all(|line| line["token_id"].is_null()),
            "a panel call carries no token id: {lines:?}"
        );
    }

    /// **THE PANEL'S TRANSACTION IS ITS OWN.** A panel operation is gated like any other machine
    /// call, and the panel must not borrow a client's record: it begins `by: panel` for the session
    /// it acts on and writes the id into every audit row. Write/read commit their records; closing
    /// the session aborts the close call's session-bound record.
    ///
    /// Ruling 2 makes that transaction **session-bound**, not device-scope: every panel operation
    /// after the create acts on a session, and the gate refuses a device-scope transaction on a
    /// session call (`txn_scope_mismatch`). "Of its own" is the property this test pins: the author
    /// is the panel door, not the caller that opened the session.
    #[tokio::test]
    async fn the_panel_uses_a_session_bound_transaction_of_its_own() {
        let fixture = fixture("panel-txn", None);
        let (app, txns) = fixture.app_and_txns();
        let client = client();
        let server = PanelServer::start(app).await;
        let token = served_token(&client, &server).await;

        let response = client
            .post(format!("{}/api/terminal/create", server.base_url))
            .header("x-summrise-panel", &token)
            .header("content-type", "application/json")
            .body(json!({ "kind": "pty" }).to_string())
            .send()
            .await
            .expect("the device answers");
        assert_eq!(response.status(), StatusCode::OK);
        let created: Value = serde_json::from_str(&response.text().await.unwrap())
            .expect("the create answer is JSON");
        let id = created["id"].as_str().expect("a session id").to_owned();

        for (method, path, body) in [
            (
                "write",
                format!("/api/terminal/{id}/write"),
                Some(json!({ "data": "echo panel\n" })),
            ),
            ("read", format!("/api/terminal/{id}/read?cursor=0"), None),
            (
                "close",
                format!("/api/terminal/{id}/close"),
                Some(json!({})),
            ),
        ] {
            let request = if method == "read" {
                client.get(format!("{}{path}", server.base_url))
            } else {
                client.post(format!("{}{path}", server.base_url))
            };
            let request = match body {
                Some(body) => request
                    .header("content-type", "application/json")
                    .body(body.to_string()),
                None => request,
            };
            let response = request
                .header("x-summrise-panel", &token)
                .send()
                .await
                .expect("the device answers");
            assert_eq!(response.status(), StatusCode::OK, "{method} {path}");
        }

        let lines: Vec<Value> = std::fs::read_to_string(fixture.config.data.join("events.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
            .collect();
        let panel_ops: Vec<&Value> = lines
            .iter()
            .filter(|line| {
                line["transport"] == "panel"
                    && line["decision"] == "allow"
                    && line["tool"]
                        .as_str()
                        .is_some_and(|tool| tool.starts_with("terminal."))
            })
            .collect();
        assert_eq!(panel_ops.len(), 4, "{lines:?}");
        assert!(
            panel_ops[0]["txn"].is_null(),
            "the create is Bootstrap and rides no transaction: {lines:?}"
        );
        for line in &panel_ops[1..] {
            let txn_id = line["txn"]
                .as_str()
                .unwrap_or_else(|| panic!("each panel operation names its transaction: {lines:?}"));
            let record = txns
                .get(&TxnId::new(txn_id))
                .unwrap_or_else(|| panic!("the transaction is in the shared registry: {txn_id}"));
            assert_eq!(
                record.by(),
                &Holder::panel(),
                "the author is the panel door, not the client"
            );
            assert_eq!(
                record.session().map(SessionRef::as_str),
                Some(id.as_str()),
                "the transaction is bound to the session it acted on"
            );
            assert!(
                record.purpose().starts_with("your panel on"),
                "the purpose is the panel's own: {}",
                record.purpose()
            );
            if line["tool"] == "terminal.close" {
                assert_eq!(
                    record.state(),
                    TxnState::Aborted,
                    "close aborted the session transaction it opened"
                );
                assert_eq!(record.reason(), Some("the terminal session closed"));
            } else {
                assert_eq!(
                    record.state(),
                    TxnState::Committed,
                    "the request committed the record it opened"
                );
            }
            assert_eq!(
                record.calls(),
                1,
                "each panel request is one call in its own unit"
            );
        }
    }

    /// **AN UNAUDITED PANEL CALL LEAVES NO WORKING RECORD.** `panel_call_begin` opens the record
    /// before it writes the authorization line; when that line cannot be written the call must not
    /// run, so the record must not stay working either. There is no audit row to pair (the write is
    /// what failed), so the registry is the evidence: nothing working, and the record that was
    /// opened is aborted with the reason.
    #[tokio::test]
    async fn an_unwritable_panel_audit_leaves_no_working_transaction() {
        let fixture = fixture("panel-audit-unwritable", None);
        let (app, txns) = fixture.app_and_txns();
        let client = client();
        let server = PanelServer::start(app).await;
        let token = served_token(&client, &server).await;

        let response = client
            .post(format!("{}/api/terminal/create", server.base_url))
            .header("x-summrise-panel", &token)
            .header("content-type", "application/json")
            .body(json!({ "kind": "pty" }).to_string())
            .send()
            .await
            .expect("the device answers");
        assert_eq!(response.status(), StatusCode::OK);
        let created: Value = serde_json::from_str(&response.text().await.unwrap())
            .expect("the create answer is JSON");
        let id = created["id"].as_str().expect("a session id").to_owned();

        // Make the log unwritable the way an occupied path makes it: `events.jsonl` becomes a
        // directory, so the next append fails and the panel must refuse the call it was opening.
        let audit = fixture.config.data.join("events.jsonl");
        std::fs::remove_file(&audit).expect("the create wrote the audit file");
        std::fs::create_dir(&audit).expect("the audit path is now unwritable");

        let response = client
            .post(format!("{}/api/terminal/{id}/write", server.base_url))
            .header("x-summrise-panel", &token)
            .header("content-type", "application/json")
            .body(json!({ "data": "must not run\n" }).to_string())
            .send()
            .await
            .expect("the device answers");
        assert_eq!(
            response.status(),
            StatusCode::INTERNAL_SERVER_ERROR,
            "an unaudited operation is refused"
        );
        let body = response.text().await.expect("the refusal is readable");
        assert!(
            body.contains("audit_unwritable") || body.contains("could not be written"),
            "the refusal names the audit: {body}"
        );

        assert_eq!(
            txns.working_count(),
            0,
            "the record begun before the failed write was aborted, not left working"
        );
        let opened = txns
            .get(&TxnId::new("txn-test-1"))
            .expect("the panel's first record is retained");
        assert_eq!(opened.state(), TxnState::Aborted, "it was aborted");
        assert!(
            opened
                .reason()
                .is_some_and(|reason| reason.contains("authorization line")),
            "the reason names what failed: {:?}",
            opened.reason()
        );
        assert!(
            std::fs::read_dir(&audit)
                .expect("the unwritable path is a directory")
                .next()
                .is_none(),
            "no audit row was fabricated where the log could not be written"
        );
    }

    /// **NO PANEL TRANSACTION OUTLIVES ITS REQUEST, AND A STALE ID BEGINS NONE.** A transaction
    /// on a session that has gone would be a working record nothing can end; a refused operation
    /// would leave the record it opened working. The first is refused before a record exists, the
    /// second aborts the record it opened, and either way the registry has nothing left working.
    #[tokio::test]
    async fn a_closed_and_a_refused_panel_session_leave_no_open_transaction() {
        let fixture = fixture("panel-txn-no-leak", None);
        let (app, txns) = fixture.app_and_txns();
        let client = client();
        let server = PanelServer::start(app).await;
        let token = served_token(&client, &server).await;

        let create = |kind: &'static str| {
            let client = client.clone();
            let server = &server;
            let token = token.clone();
            async move {
                let response = client
                    .post(format!("{}/api/terminal/create", server.base_url))
                    .header("x-summrise-panel", &token)
                    .header("content-type", "application/json")
                    .body(json!({ "kind": kind }).to_string())
                    .send()
                    .await
                    .expect("the device answers");
                assert_eq!(response.status(), StatusCode::OK);
                let created: Value = serde_json::from_str(&response.text().await.unwrap())
                    .expect("the create answer is JSON");
                created["id"].as_str().expect("a session id").to_owned()
            }
        };

        // A live session that is closed first: a write afterwards names no live session, so the
        // panel begins no transaction at all (the capability's own refusal is the answer).
        let closed = create("pty").await;
        let response = client
            .post(format!("{}/api/terminal/{closed}/close", server.base_url))
            .header("x-summrise-panel", &token)
            .header("content-type", "application/json")
            .body(json!({}).to_string())
            .send()
            .await
            .expect("the device answers");
        assert_eq!(response.status(), StatusCode::OK);
        let response = client
            .post(format!("{}/api/terminal/{closed}/write", server.base_url))
            .header("x-summrise-panel", &token)
            .header("content-type", "application/json")
            .body(json!({ "data": "too late\n" }).to_string())
            .send()
            .await
            .expect("the device answers");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            txns.working_count(),
            0,
            "a stale session begins no record to leak"
        );

        // A live session whose operation is refused: the record the request opened is aborted and
        // its ending is on the audit, so the group is closed rather than orphaned.
        let live = create("pty").await;
        let response = client
            .post(format!("{}/api/terminal/{live}/resize", server.base_url))
            .header("x-summrise-panel", &token)
            .header("content-type", "application/json")
            .body(json!({ "rows": 0, "cols": 0 }).to_string())
            .send()
            .await
            .expect("the device answers");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            txns.working_count(),
            0,
            "a refused operation aborts the record it opened"
        );

        let lines: Vec<Value> = std::fs::read_to_string(fixture.config.data.join("events.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
            .collect();
        let resize = lines
            .iter()
            .find(|line| line["tool"] == "terminal.resize" && line["event"] == "begin")
            .expect("the refused resize was authorized first");
        let txn = resize["txn"]
            .as_str()
            .expect("the resize rode a transaction");
        let abort = lines
            .iter()
            .find(|line| line["tool"] == "txn.abort" && line["txn"] == json!(txn))
            .expect("the abort is on the audit");
        assert_eq!(abort["event"], "begin", "{abort}");
        assert_eq!(
            abort["args"], "purpose=your panel on session-2",
            "the purpose names the panel's own unit: {abort}"
        );
        let abort_end = lines
            .iter()
            .find(|line| line["event"] == "end" && line["id"] == abort["id"])
            .expect("the abort has an end line");
        assert_eq!(abort_end["outcome"], "aborted", "{abort_end}");
        assert_eq!(
            txns.get(&TxnId::new(txn)).map(|record| record.state()),
            Some(TxnState::Aborted),
            "the receipt is aborted, not left working"
        );
    }

    /// A panel operation is a call in the journal's sense too: the person at the machine is not the
    /// one actor whose work the record cannot show.
    #[tokio::test]
    async fn a_panel_operation_is_a_journal_call_pair_sharing_one_trace() {
        let fixture = fixture("panel-journal-calls", None);
        let bus = Arc::new(
            summrise_bus::Bus::open(fixture.config.data.join("journal"))
                .expect("the journal opens"),
        );
        let client = client();
        let server = PanelServer::start(fixture.app_with_bus(Some(Arc::clone(&bus)))).await;
        let token = served_token(&client, &server).await;

        let response = client
            .post(format!("{}/api/terminal/create", server.base_url))
            .header("x-summrise-panel", &token)
            .header("content-type", "application/json")
            .body(json!({ "kind": "pty" }).to_string())
            .send()
            .await
            .expect("the device answers");
        assert_eq!(response.status(), StatusCode::OK);
        let created: Value = serde_json::from_str(&response.text().await.unwrap())
            .expect("the create answer is JSON");
        let id = created["id"].as_str().expect("a session id").to_owned();
        let response = client
            .post(format!("{}/api/terminal/{id}/close", server.base_url))
            .header("x-summrise-panel", &token)
            .header("content-type", "application/json")
            .body(json!({}).to_string())
            .send()
            .await
            .expect("the device answers");
        assert_eq!(response.status(), StatusCode::OK);

        let mut subscription = bus.subscribe(1).expect("the journal replays");
        let mut calls = Vec::new();
        while let Some(event) = subscription.try_next() {
            if event.kind.starts_with("call.") {
                calls.push(event);
            }
        }
        assert_eq!(
            calls
                .iter()
                .map(|event| event.kind.as_str())
                .collect::<Vec<_>>(),
            vec![
                "call.started",
                "call.finished",
                "call.started",
                "call.finished"
            ],
            "create and close are two calls, each a pair: {calls:?}"
        );
        assert_eq!(calls[0].payload["tool"], "terminal.create");
        assert_eq!(calls[2].payload["tool"], "terminal.close");
        let first = calls[0].trace.clone().expect("the pair carries a trace");
        assert_eq!(calls[1].trace, Some(first.clone()), "one trace per call");
        assert_ne!(
            calls[2].trace,
            Some(first),
            "a second call has its own trace, not the first's"
        );
        assert_eq!(calls[0].payload["door"], "panel");
        assert_eq!(
            calls[3].payload["door"], "panel",
            "the finished half of the close names the door too: {:?}",
            calls[3].payload
        );
    }

    #[tokio::test]
    async fn the_panel_snapshot_does_not_carry_the_panel_token() {
        let fixture = fixture("panel-snapshot-token", None);
        let client = client();
        let server = PanelServer::start(fixture.app()).await;
        let token = served_token(&client, &server).await;

        let response = client
            .get(format!("{}/api/panel", server.base_url))
            .header(PANEL_TOKEN_HEADER, &token)
            .send()
            .await
            .expect("the device answers");
        let status = response.status();
        let body = response.text().await.expect("the answer is text");

        assert_eq!(status, StatusCode::OK);
        assert!(
            body.contains("\"version\""),
            "the snapshot is the panel's JSON: {body}"
        );
        assert!(
            body.contains("\"data_dir\""),
            "the local section needs the data directory: {body}"
        );
        assert!(
            !body.contains(&token),
            "the token the HTML carries is not in the snapshot: {body}"
        );
    }

    #[tokio::test]
    async fn the_runs_route_answers_the_full_command_for_the_transcript() {
        let fixture = fixture("panel-run", None);
        let record = serde_json::json!({
            "id": "run-1",
            "command": "cmd /c echo srm_deadbeef0123456789",
            "args": [],
            "cwd": "C:\\ProgramData\\Summrise\\workspace",
            "exit_code": 0,
            "timed_out": false,
            "duration_ms": 42,
            "started_at_ms": 1,
            "stdout_bytes": 26,
            "stderr_bytes": 0
        });
        std::fs::write(
            fixture.config.data.join("runs.jsonl"),
            format!("{record}\n"),
        )
        .expect("the run history is written");

        let client = client();
        let server = PanelServer::start(fixture.app()).await;
        let token = served_token(&client, &server).await;

        let anonymous = client
            .get(format!("{}/api/runs/run-1", server.base_url))
            .send()
            .await
            .expect("the anonymous request runs");
        assert_eq!(
            anonymous.status(),
            StatusCode::FORBIDDEN,
            "a page without this boot's token must not read a command line"
        );

        let answer = client
            .get(format!("{}/api/runs/run-1", server.base_url))
            .header("x-summrise-panel", &token)
            .send()
            .await
            .expect("the authorized request runs");
        assert_eq!(answer.status(), StatusCode::OK);
        let body: serde_json::Value =
            serde_json::from_str(&answer.text().await.expect("the answer is text"))
                .expect("the answer is JSON");
        assert_eq!(body["run"]["command"], "cmd /c echo srm_deadbeef0123456789");
        assert_eq!(body["run"]["exit_code"], 0);
        assert_eq!(
            body["run"]["stdout_bytes"], 26,
            "the history says the size, not the body"
        );
    }

    /// The transcript's audit pair for a tool call, as `events.jsonl` spells it.
    fn call_begin(id: u64, at: u64, tool: &str, args: Option<&str>) -> Value {
        json!({
            "id": id,
            "ts_ms": at,
            "event": "begin",
            "tool": tool,
            "decision": "allow",
            "transport": "loopback",
            "args": args,
        })
    }

    fn call_end(id: u64, at: u64, ok: bool, run_id: Option<&str>) -> Value {
        json!({
            "id": id,
            "ts_ms": at,
            "event": "end",
            "ok": ok,
            "error_kind": if ok { None } else { Some("refused") },
            "transport": "loopback",
            "run_id": run_id,
        })
    }

    fn write_audit(fixture: &Fixture, lines: &[Value]) {
        let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
        fs::write(fixture.config.data.join("events.jsonl"), text)
            .expect("the audit fixture is written");
    }

    /// The page API binding is built from the actual HTTP call: its method, its request path
    /// exactly as the sender wrote it (query included, because that is what the sender hashed),
    /// and no body for a GET.
    #[test]
    fn the_page_api_binding_is_the_method_and_the_request_path() {
        let method = Method::GET;
        let uri: Uri = "/api/activity?after=1.2&limit=50".parse().expect("a URI");
        match page_api_binding(&method, &uri) {
            crate::principal::RequestBinding::PageApi { method, path, body } => {
                assert_eq!(method, "GET");
                assert_eq!(path, "/api/activity?after=1.2&limit=50");
                assert!(body.is_none(), "a GET has no body to bind");
            }
            other => panic!("a page API call must bind as PageApi, got {other:?}"),
        }
    }

    #[test]
    fn a_page_proof_for_one_request_is_refused_at_another() {
        use crate::principal::RequestBinding;
        use summrise_protocol::Role;

        let target = format!("panel:{}", "ab".repeat(32));
        let replay = crate::principal::ReplayLog::new();
        let pin = crate::node::WorkspacePin::from_credential(&"07".repeat(16), 1);
        let door = crate::remote::PrincipalDoor {
            target: &target,
            pin: Some(pin),
            replay: &replay,
            root_key: Some(ed25519_dalek::SigningKey::from_bytes(&[0x44; 32]).verifying_key()),
        };
        let auth = crate::ops_console::ConsoleAuth {
            c1_verify: true,
            ..crate::ops_console::ConsoleAuth::default()
        };
        let now = 1_700_000_000_000;
        let own = RequestBinding::PageApi {
            method: "GET",
            path: "/api/activity",
            body: None,
        };
        let text = serde_json::to_string(&crate::remote::tests::signed_principal_bound_to(
            &target,
            Role::Admin,
            None,
            &own,
        ))
        .expect("a credential value");
        let mut headers = HeaderMap::new();
        headers.insert(
            crate::ops_console::PRINCIPAL_CREDENTIAL_HEADER,
            text.parse().expect("a header value"),
        );
        let authorize = |request: &RequestBinding<'_>| {
            authorize_page_api(Some(&door), &auth, &headers, request, now)
        };

        assert_eq!(
            authorize(&RequestBinding::PageApi {
                method: "GET",
                path: "/api/other",
                body: None,
            }),
            Err(crate::ops_console::Refusal::PrincipalDenied(
                "request_mismatch"
            )),
            "a proof for one page call never authorizes another"
        );
        assert!(
            matches!(
                authorize(&own),
                Ok(crate::ops_console::Admission::Principal(_))
            ),
            "a mismatch consumes no nonce: the proof is still good for its own call"
        );
    }

    // ---- C3: panel routes accept a verified principal beside the panel token ----

    fn principal_panel_device() -> String {
        "ab".repeat(32)
    }

    fn principal_panel_app(fixture: &Fixture) -> Router {
        fixture.app_with_console_auth(crate::ops_console::ConsoleAuth {
            device_id: Some(principal_panel_device()),
            key: Some(ed25519_dalek::SigningKey::from_bytes(&[0x44; 32]).verifying_key()),
            c1_verify: true,
            ..crate::ops_console::ConsoleAuth::default()
        })
    }

    fn principal_panel_credential(
        role: summrise_protocol::Role,
        binding: &crate::principal::RequestBinding<'_>,
    ) -> String {
        let target = format!("panel:{}", principal_panel_device());
        let now = now_ms().max(0) as u64;
        serde_json::to_string(&crate::remote::tests::signed_principal_with_epoch_bound_to(
            &target,
            role,
            None,
            now,
            1,
            now + 60_000,
            binding,
        ))
        .expect("a credential value")
    }

    fn principal_panel_request(
        method: &str,
        path: &str,
        credential: Option<&str>,
        panel_token: Option<&str>,
        body: Option<Value>,
    ) -> Request<Body> {
        let mut builder = Request::builder().method(method).uri(path);
        if let Some(credential) = credential {
            builder = builder.header(crate::ops_console::PRINCIPAL_CREDENTIAL_HEADER, credential);
        }
        if let Some(token) = panel_token {
            builder = builder.header("x-summrise-panel", token);
        }
        let payload = if let Some(body) = body {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(body.to_string())
        } else {
            Body::empty()
        };
        let mut request = builder.body(payload).expect("the request builds");
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 23_456))));
        request
    }

    /// The priority the dual-read promises: the panel token is checked first and
    /// short-circuits, so a request carrying both is answered by the token and the
    /// principal's single-use proof is not burned - it still verifies on its own afterwards.
    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn the_panel_token_short_circuits_before_a_presented_principal() {
        use crate::principal::RequestBinding;
        use summrise_protocol::Role;

        let _guard = crate::node::EPOCH_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(
            &"07".repeat(16),
            1,
        ));
        let fixture = fixture("panel-principal-priority", None);
        fixture.store.save(&fixture.store.initial()).expect("state");
        let app = principal_panel_app(&fixture);

        let panel_token = boot_token(app.clone()).await;

        let binding = RequestBinding::PageApi {
            method: "GET",
            path: "/api/panel/workspace",
            body: None,
        };
        let credential = principal_panel_credential(Role::Admin, &binding);

        // Both credentials presented: the token answers the call.
        let (status, _) = send(
            app.clone(),
            principal_panel_request(
                "GET",
                "/api/panel/workspace",
                Some(&credential),
                Some(&panel_token),
                None,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "the token admits the call");

        // The same proof, now alone, still verifies: the token short-circuit spent no nonce.
        let (status, value) = send(
            app.clone(),
            principal_panel_request("GET", "/api/panel/workspace", Some(&credential), None, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "the proof was not burned: {value}");

        // And now it is spent: the next presentation is a replay.
        let (status, _) = send(
            app,
            principal_panel_request("GET", "/api/panel/workspace", Some(&credential), None, None),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "a replayed proof is refused");
    }

    /// C3 shared operator identity: the one operator holder's principal is admitted at
    /// either device's panel door (each boot verifies offline against the same pinned
    /// workspace, bound to its own `panel:<device>` target), a credential minted for one
    /// device is refused at the other, and neither the gate nor a refusal writes an
    /// audit row — the handler's rows, when it writes any, are the only ones.
    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn a_principal_minted_for_one_device_opens_only_that_devices_panel() {
        use crate::principal::RequestBinding;
        use summrise_protocol::Role;

        let _guard = crate::node::EPOCH_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(
            &"07".repeat(16),
            1,
        ));

        fn app_for(name: &str, device: &str) -> (Fixture, Router) {
            let fixture = fixture(name, None);
            fixture.store.save(&fixture.store.initial()).expect("state");
            let app = fixture.app_with_console_auth(crate::ops_console::ConsoleAuth {
                device_id: Some(device.to_string()),
                key: Some(ed25519_dalek::SigningKey::from_bytes(&[0x44; 32]).verifying_key()),
                c1_verify: true,
                ..crate::ops_console::ConsoleAuth::default()
            });
            (fixture, app)
        }

        fn credential_for(device: &str, binding: &crate::principal::RequestBinding<'_>) -> String {
            let target = format!("panel:{device}");
            let now = now_ms().max(0) as u64;
            serde_json::to_string(&crate::remote::tests::signed_principal_with_epoch_bound_to(
                &target,
                Role::Admin,
                None,
                now,
                1,
                now + 60_000,
                binding,
            ))
            .expect("a credential value")
        }

        let device_a = "aa".repeat(32);
        let device_b = "bb".repeat(32);
        let (fixture_a, app_a) = app_for("panel-principal-xdevice-a", &device_a);
        let (fixture_b, app_b) = app_for("panel-principal-xdevice-b", &device_b);
        let binding = RequestBinding::PageApi {
            method: "GET",
            path: "/api/panel/workspace",
            body: None,
        };
        fn audit_len(fixture: &Fixture) -> usize {
            fs::read_to_string(fixture.config.data.join("events.jsonl"))
                .unwrap_or_default()
                .lines()
                .count()
        }
        let audit_a = audit_len(&fixture_a);
        let audit_b = audit_len(&fixture_b);

        // The same operator holder, switched to device B: B's own door admits it.
        let credential_b = credential_for(&device_b, &binding);
        let (status, value) = send(
            app_b.clone(),
            principal_panel_request(
                "GET",
                "/api/panel/workspace",
                Some(&credential_b),
                None,
                None,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{value}");

        // That credential names B's panel door, so A's door refuses it.
        let (status, _) = send(
            app_a.clone(),
            principal_panel_request(
                "GET",
                "/api/panel/workspace",
                Some(&credential_b),
                None,
                None,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "audience is per-device");

        // Minted for A, it opens A — the shared identity carries across devices because
        // both doors verify the same holder against the same pinned workspace.
        let credential_a = credential_for(&device_a, &binding);
        let (status, value) = send(
            app_a.clone(),
            principal_panel_request(
                "GET",
                "/api/panel/workspace",
                Some(&credential_a),
                None,
                None,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{value}");

        // No credential and no panel token: refused at this door too.
        let (status, _) = send(
            app_b,
            principal_panel_request("GET", "/api/panel/workspace", None, None, None),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "no credential, no admission");

        // One admission per call, no gate row: neither boot's audit grew.
        assert_eq!(
            audit_len(&fixture_a),
            audit_a,
            "the gate writes no audit row"
        );
        assert_eq!(
            audit_len(&fixture_b),
            audit_b,
            "the gate writes no audit row"
        );
    }

    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn a_bad_member_or_absent_principal_is_refused_at_the_panel() {
        use crate::principal::RequestBinding;
        use summrise_protocol::Role;

        let _guard = crate::node::EPOCH_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(
            &"07".repeat(16),
            1,
        ));
        let fixture = fixture("panel-principal-refused", None);
        fixture.store.save(&fixture.store.initial()).expect("state");
        let app = principal_panel_app(&fixture);

        let binding = RequestBinding::PageApi {
            method: "GET",
            path: "/api/panel/workspace",
            body: None,
        };
        let credential = principal_panel_credential(Role::Admin, &binding);

        // A proof made for one call never authorizes another.
        let (status, _) = send(
            app.clone(),
            principal_panel_request("GET", "/api/panel/ops", Some(&credential), None, None),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "a proof for another call");

        // A tampered root signature is refused before anything in the claim is believed.
        let mut tampered: Value =
            serde_json::from_str(&credential).expect("the credential is JSON");
        tampered["assertion"]["signature"] = json!("00".repeat(64));
        let tampered = tampered.to_string();
        let (status, _) = send(
            app.clone(),
            principal_panel_request("GET", "/api/panel/workspace", Some(&tampered), None, None),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "a bad signature");

        // The panel door is an administrative door: a member's assertion is not enough.
        let member = principal_panel_credential(Role::Member, &binding);
        let (status, _) = send(
            app.clone(),
            principal_panel_request("GET", "/api/panel/workspace", Some(&member), None, None),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "a member at the panel door");

        // No principal and no panel token: still refused, with the same generic answer.
        let (status, value) = send(
            app,
            principal_panel_request("GET", "/api/panel/workspace", None, None, None),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(value["error"], "unauthorized");
    }

    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn a_verified_principal_opens_panel_posts_bound_to_their_body() {
        use crate::principal::RequestBinding;
        use summrise_protocol::Role;

        let _guard = crate::node::EPOCH_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(
            &"07".repeat(16),
            1,
        ));
        let fixture = fixture("panel-principal-post", None);
        fixture.store.save(&fixture.store.initial()).expect("state");
        let app = principal_panel_app(&fixture);

        // A no-body POST bound to method and path: admitted, and the handler runs (200).
        let stop_binding = RequestBinding::PageApi {
            method: "POST",
            path: "/api/panel/browser/stop",
            body: None,
        };
        let stop_credential = principal_panel_credential(Role::Admin, &stop_binding);
        let (status, value) = send(
            app.clone(),
            principal_panel_request(
                "POST",
                "/api/panel/browser/stop",
                Some(&stop_credential),
                None,
                None,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{value}");

        // A JSON POST: the proof is bound to the parsed body, so the same credential under a
        // different body is refused, and the correctly bound one passes the gate (the handler
        // itself may then accept or refuse the create on its own terms).
        let sent = json!({ "kind": "pty" });
        let other = json!({ "kind": "serial", "port": "COM3" });
        let create_binding = RequestBinding::PageApi {
            method: "POST",
            path: "/api/terminal/create",
            body: Some(&other),
        };
        let create_credential = principal_panel_credential(Role::Admin, &create_binding);
        let (status, _) = send(
            app.clone(),
            principal_panel_request(
                "POST",
                "/api/terminal/create",
                Some(&create_credential),
                None,
                Some(sent.clone()),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "a proof for another body");

        // A fresh app (hence a fresh replay log): the stop above consumed this holder's
        // one proof nonce, and the test signer reuses it.
        let app = principal_panel_app(&fixture);
        let create_binding = RequestBinding::PageApi {
            method: "POST",
            path: "/api/terminal/create",
            body: Some(&sent),
        };
        let create_credential = principal_panel_credential(Role::Admin, &create_binding);
        let (status, value) = send(
            app,
            principal_panel_request(
                "POST",
                "/api/terminal/create",
                Some(&create_credential),
                None,
                Some(sent),
            ),
        )
        .await;
        assert_ne!(
            status,
            StatusCode::FORBIDDEN,
            "a correctly bound proof passes the panel gate: {value}"
        );
    }

    /// A real MCP client for the route tests: the streamable transport's handshake, then tool calls.
    ///
    /// The activity page reads a session's goal from the live registry, and `terminal.create` /
    /// `terminal.goal` are the surfaces that write one; a route test that needs a goal must
    /// therefore be a client of `/mcp`.
    struct McpClient {
        http: reqwest::Client,
        url: String,
        token: String,
        session: String,
        protocol: String,
        next_id: u64,
    }

    /// The one JSON-RPC message in an MCP answer, read off the streamable HTTP transport.
    async fn mcp_message(response: reqwest::Response) -> Value {
        let body = response.text().await.expect("the MCP answer is text");
        let data = body
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(str::trim)
            .rfind(|data| !data.is_empty())
            .unwrap_or_else(|| panic!("no JSON-RPC message in {body:?}"));
        serde_json::from_str(data).expect("the JSON-RPC data is JSON")
    }

    impl McpClient {
        async fn start(base_url: &str, token: &str) -> McpClient {
            let http = client();
            let url = format!("{base_url}/mcp");
            let response = http
                .post(&url)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .header("accept", "application/json, text/event-stream")
                .body(
                    json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "initialize",
                        "params": {
                            "protocolVersion": "2025-06-18",
                            "capabilities": {},
                            "clientInfo": { "name": "activity-route-test", "version": "0.1.0" }
                        }
                    })
                    .to_string(),
                )
                .send()
                .await
                .expect("the MCP handshake answers");
            assert_eq!(
                response.status(),
                StatusCode::OK,
                "the handshake is answered"
            );
            let session = response
                .headers()
                .get("mcp-session-id")
                .expect("initialize binds a session")
                .to_str()
                .expect("the session id is ASCII")
                .to_owned();
            let message = mcp_message(response).await;
            let protocol = message["result"]["protocolVersion"]
                .as_str()
                .expect("the handshake names a protocol")
                .to_owned();
            let mcp = McpClient {
                http,
                url,
                token: token.to_owned(),
                session,
                protocol,
                next_id: 2,
            };
            let initialized = mcp
                .post(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
                .await;
            assert_eq!(
                initialized.status(),
                StatusCode::ACCEPTED,
                "the initialized notification is accepted"
            );
            mcp
        }

        async fn post(&self, body: Value) -> reqwest::Response {
            self.http
                .post(&self.url)
                .header("authorization", format!("Bearer {}", self.token))
                .header("content-type", "application/json")
                .header("accept", "application/json, text/event-stream")
                .header("mcp-session-id", &self.session)
                .header("mcp-protocol-version", &self.protocol)
                .body(body.to_string())
                .send()
                .await
                .expect("the MCP server answers")
        }

        /// One tool call; its answer's text is the tool's JSON document.
        async fn call(&mut self, tool: &str, arguments: Value) -> Value {
            let id = self.next_id;
            self.next_id += 1;
            let response = self
                .post(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "tools/call",
                    "params": { "name": tool, "arguments": arguments }
                }))
                .await;
            assert_eq!(response.status(), StatusCode::OK, "{tool} is answered");
            let message = mcp_message(response).await;
            assert_eq!(
                message["result"]["isError"], false,
                "{tool} succeeded: {message}"
            );
            let text = message["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_else(|| panic!("{tool} answers text: {message}"));
            serde_json::from_str(text).expect("the tool's text is JSON")
        }
    }

    #[tokio::test]
    async fn the_panel_snapshot_never_carries_the_install_token() {
        let token = token_hex();
        let fixture = fixture("panel-snapshot-install-token", Some(&token));
        let client = client();
        let server = PanelServer::start(fixture.app()).await;
        let panel_token = served_token(&client, &server).await;

        let response = client
            .get(format!("{}/api/panel", server.base_url))
            .header(PANEL_TOKEN_HEADER, &panel_token)
            .send()
            .await
            .expect("the device answers");
        let status = response.status();
        let body = response.text().await.expect("the answer is text");

        assert_eq!(status, StatusCode::OK);
        assert!(
            !body.contains(&token),
            "the install token is the owner credential and is named by file, not printed: {body}"
        );
    }

    #[tokio::test]
    async fn the_enroll_endpoint_needs_the_panel_token_and_writes_nothing_without_it() {
        let fixture = fixture("panel-enroll-no-token", None);
        let console = MockConsole::start().await;
        let client = client();
        let server = PanelServer::start(fixture.app()).await;
        let token = served_token(&client, &server).await;
        let wrong = format!(
            "{}{}",
            if token.starts_with('0') { '1' } else { '0' },
            &token[1..]
        );
        let body = json!({ "console_url": console.base_url, "code": "a".repeat(64) });

        for presented in [None, Some(wrong.as_str()), Some("not-hex")] {
            let (status, answer, text) =
                post_enroll(&client, &server.base_url, presented, body.clone()).await;

            assert_eq!(status, StatusCode::FORBIDDEN, "{presented:?}: {text}");
            assert_eq!(
                answer,
                json!({ "error": "unauthorized" }),
                "{presented:?}: {text}"
            );
        }

        assert!(
            !fixture.config.data.join("console.json").exists(),
            "a refused request arms no console link"
        );
        assert!(
            !fixture.config.data.join("console-token.json").exists(),
            "a refused request writes no token"
        );
        assert!(
            console.requests().is_empty(),
            "a refused request never reaches the console"
        );
    }

    #[tokio::test]
    async fn the_panel_enrols_this_machine_and_answers_its_id_and_whether_it_restarts() {
        let fixture = fixture("panel-enroll-ok", None);
        let console = MockConsole::start().await;
        let client = client();
        let calls = Arc::new(AtomicU64::new(0));
        let recorder = calls.clone();
        let hook: crate::restart::Hook = Arc::new(move || {
            recorder.fetch_add(1, Ordering::SeqCst);
        });
        let server = PanelServer::start(fixture.app_with_restart(hook)).await;
        let token = served_token(&client, &server).await;
        let code = "a".repeat(64);

        let (status, answer, text) = post_enroll(
            &client,
            &server.base_url,
            Some(&token),
            json!({ "console_url": console.base_url.clone(), "code": code.clone() }),
        )
        .await;

        assert_eq!(status, StatusCode::OK, "{text}");
        let id = answer["id"]
            .as_str()
            .expect("the answer names the device id")
            .to_owned();
        assert_eq!(id.len(), 64, "the id is the identity's public key in hex");
        assert_eq!(
            answer.as_object().map(|object| object.len()),
            Some(2),
            "the answer is the id and the restart fact: {text}"
        );
        assert_eq!(
            answer["restarting"], false,
            "a standalone start is not restarted: it would not come back"
        );
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "a standalone start never asks the restart hook"
        );
        assert!(
            !text.contains(&console.token(0)),
            "the console token never comes back in the answer: {text}"
        );

        let token_file: Value = serde_json::from_slice(
            &fs::read(fixture.config.data.join("console-token.json"))
                .expect("the registration response is written"),
        )
        .expect("the token file is JSON");
        assert_eq!(token_file["id"], id);
        assert_eq!(token_file["token"], console.token(0));

        let link: Value = serde_json::from_slice(
            &fs::read(fixture.config.data.join("console.json"))
                .expect("the console link is written"),
        )
        .expect("the console link is JSON");
        assert_eq!(link["url"], console.base_url);

        let registrations = console.requests();
        assert_eq!(registrations.len(), 1, "one registration was sent");
        assert_eq!(registrations[0]["id"], id);
        assert_eq!(registrations[0]["code"], code);
        assert_eq!(
            registrations[0]["signature"].as_str().map(str::len),
            Some(128),
            "the registration is signed with the device identity"
        );
    }

    #[tokio::test]
    async fn a_supervised_enrolment_asks_for_a_restart_after_writing_the_link() {
        let fixture = fixture_with_release(
            "panel-enroll-restart",
            None,
            Some("2.0.3"),
            Some("b1946ac92492d2347c6235b4d2611184"),
            Some(Channel::Stable),
        );
        let console = MockConsole::start().await;
        let client = client();
        let calls = Arc::new(AtomicU64::new(0));
        let link_seen = Arc::new(AtomicU64::new(0));
        let data = fixture.config.data.clone();
        let recorder = calls.clone();
        let link = link_seen.clone();
        let hook: crate::restart::Hook = Arc::new(move || {
            recorder.fetch_add(1, Ordering::SeqCst);
            if data.join("console.json").exists() {
                link.fetch_add(1, Ordering::SeqCst);
            }
        });
        let server = PanelServer::start(fixture.app_with_restart(hook)).await;
        let token = served_token(&client, &server).await;

        let (status, answer, text) = post_enroll(
            &client,
            &server.base_url,
            Some(&token),
            json!({ "console_url": console.base_url.clone(), "code": "a".repeat(64) }),
        )
        .await;

        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(
            answer["restarting"], true,
            "a supervised start asks for the restart"
        );
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "the hook is asked exactly once"
        );
        assert_eq!(
            link_seen.load(Ordering::SeqCst),
            1,
            "the console link existed when the hook was asked, not merely when the answer arrived"
        );
    }

    #[tokio::test]
    async fn a_second_panel_enrolment_needs_force_and_then_replaces_the_token() {
        let fixture = fixture("panel-enroll-conflict", None);
        let console = MockConsole::start().await;
        let client = client();
        let server = PanelServer::start(fixture.app()).await;
        let token = served_token(&client, &server).await;
        let token_path = fixture.config.data.join("console-token.json");

        let (status, _, text) = post_enroll(
            &client,
            &server.base_url,
            Some(&token),
            json!({ "console_url": console.base_url.clone(), "code": "a".repeat(64) }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let before = fs::read(&token_path).expect("the first registration is on disk");

        let (status, answer, text) = post_enroll(
            &client,
            &server.base_url,
            Some(&token),
            json!({ "console_url": console.base_url.clone(), "code": "b".repeat(64) }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
        let sentence = answer["error"]
            .as_str()
            .expect("the refusal is the device's sentence");
        assert!(
            sentence.contains("already exists"),
            "the sentence names the conflict: {sentence}"
        );
        assert!(
            sentence.contains("--force"),
            "the sentence names the flag the form maps: {sentence}"
        );
        assert_eq!(
            fs::read(&token_path).expect("the first registration is kept"),
            before,
            "a refused replacement leaves the old token alone"
        );
        assert_eq!(
            console.requests().len(),
            1,
            "a refused replacement does not spend the second code"
        );

        let (status, answer, text) = post_enroll(
            &client,
            &server.base_url,
            Some(&token),
            json!({
                "console_url": console.base_url.clone(),
                "code": "b".repeat(64),
                "force": true,
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(answer["id"].as_str().map(str::len), Some(64));
        assert_eq!(
            console.requests().len(),
            2,
            "the forced run reaches the console"
        );
        let after: Value = serde_json::from_slice(
            &fs::read(&token_path).expect("the replaced registration is on disk"),
        )
        .expect("the token file is JSON");
        assert_eq!(
            after["token"],
            console.token(1),
            "force replaces the token with the new registration"
        );
    }

    #[tokio::test]
    async fn a_non_loopback_peer_cannot_read_the_panel_or_enrol() {
        let fixture = fixture("panel-enroll-non-loopback", None);
        let console = MockConsole::start().await;
        let app = fixture.app();
        let remote = SocketAddr::from(([203, 0, 113, 10], 40_123));

        // The token is only reachable on loopback: the bootstrap door that mints it refuses a
        // remote peer, and so does every read that carries it.
        let token = boot_token(app.clone()).await;

        let mut request = get("/api/panel", None);
        request.extensions_mut().insert(ConnectInfo(remote));
        let response = app
            .clone()
            .oneshot(request)
            .await
            .expect("the router answers");
        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "the panel read carries this boot's token; a non-loopback reader is refused"
        );

        let mut request = post_enroll_request(
            Some(&token),
            json!({ "console_url": console.base_url, "code": "a".repeat(64) }),
        );
        request.extensions_mut().insert(ConnectInfo(remote));
        let (status, answer) = send(app, request).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(
            answer,
            json!({ "error": "loopback_only" }),
            "the peer is refused even with the right token"
        );
        assert!(
            !fixture.config.data.join("console.json").exists(),
            "a non-loopback request arms no console link"
        );
        assert!(
            !fixture.config.data.join("console-token.json").exists(),
            "a non-loopback request writes no token"
        );
        assert!(
            console.requests().is_empty(),
            "a non-loopback request never reaches the console"
        );
    }

    #[tokio::test]
    async fn panel_terminal_read_exposes_a_real_temporary_pty_exit() {
        let fixture = fixture("panel-read-exit-projection", None);
        let http = client();
        let server = PanelServer::start(fixture.app()).await;
        let token = served_token(&http, &server).await;
        let created = http
            .post(format!("{}/api/terminal/create", server.base_url))
            .header(PANEL_TOKEN_HEADER, &token)
            .header(header::CONTENT_TYPE, "application/json")
            .body(json!({"kind":"pty"}).to_string())
            .send()
            .await
            .expect("temporary PTY create");
        assert_eq!(created.status(), StatusCode::OK);
        let created: Value = serde_json::from_str(&created.text().await.unwrap()).unwrap();
        let id = created["id"].as_str().expect("temporary PTY id");
        // THE LINE ENDS WITH CRLF, BECAUSE CR IS THE RETURN KEY ON EVERY PLATFORM. A Unix pty
        // takes a bare LF as the end of a line, so `exit 7\n` runs the command there. A Windows
        // ConPTY console does not: its input pipe carries KEYSTROKES, and the console runs a
        // line only when it is given the RETURN key. A bare LF is not that key — PowerShell
        // draws its `>>` continuation prompt and cmd.exe echoes the text and waits — so the
        // command never runs, the shell never exits, and the session is alive for ever. The
        // capability's own Windows round trip (capabilities/terminal.rs) and the launcher's
        // ConPTY round trip both type CRLF for the same reason, and both pass on Windows.
        //
        // MEASURED ON A REAL WINDOWS DEVICE, not inferred: `exit 7\n` left the session alive
        // with no exit code at all, and `exit 7\r\n` ended it with exit code 7 and no signal.
        let written = http
            .post(format!("{}/api/terminal/{id}/write", server.base_url))
            .header(PANEL_TOKEN_HEADER, &token)
            .header(header::CONTENT_TYPE, "application/json")
            .body(json!({"data":"exit 7\r\n"}).to_string())
            .send()
            .await
            .expect("temporary PTY exit command");
        assert_eq!(written.status(), StatusCode::OK);
        // The wait is for the session's END, not for one field of it: a Windows ConPTY round trip
        // (spawn, write, the shell's own exit, the reader's EOF) is far slower than a Unix pty,
        // and the same capability's own round-trip test waits twenty seconds for exactly this
        // observation. The budget is not what the earlier failure was: that run never typed a
        // RETURN, so the shell never ran the command and never ended — no wait could have
        // answered it.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        let mut cursor = 0;
        let ended = loop {
            let read = http
                .get(format!(
                    "{}/api/terminal/{id}/read?cursor={cursor}&wait_ms=250",
                    server.base_url
                ))
                .header(PANEL_TOKEN_HEADER, &token)
                .send()
                .await
                .expect("temporary PTY read");
            assert_eq!(read.status(), StatusCode::OK);
            let read: Value = serde_json::from_str(&read.text().await.unwrap()).unwrap();
            if read.get("alive").is_none()
                || read["alive"] == false
                || tokio::time::Instant::now() >= deadline
            {
                break read;
            }
            cursor = read["cursor"].as_u64().expect("absolute stream cursor");
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        let closed = http
            .post(format!("{}/api/terminal/{id}/close", server.base_url))
            .header(PANEL_TOKEN_HEADER, &token)
            .send()
            .await
            .expect("only the temporary PTY closes");
        assert_eq!(closed.status(), StatusCode::OK);
        assert_eq!(
            ended["alive"], false,
            "the real ended session must reach the view"
        );
        assert_eq!(
            ended["exit_code"], 7,
            "the child's observed exit code must reach the view"
        );
        assert_eq!(ended.get("signal"), Some(&Value::Null));
    }

    #[test]
    fn the_audit_tail_skips_long_trailing_blank_windows() {
        let fixture = fixture("panel-audit-tail-trailing-blanks", None);
        let path = fixture.config.data.join("events.jsonl");

        for count in [0usize, 1, 200, 201] {
            let mut text = String::new();
            for id in 0..count {
                text.push_str(&format!("{}\n", json!({"id": id})));
            }
            text.push_str(&"\n".repeat(65_536));
            fs::write(&path, text).expect("the trailing-blank fixture is written");

            let tail = read_audit_tail(&path, 200).expect("the audit is readable");
            let expected: Vec<Value> = (count.saturating_sub(200)..count)
                .map(|id| json!({"id": id}))
                .collect();
            assert_eq!(tail.lines, expected);
            assert_eq!(tail.truncated, count > 200);

            let zero = read_audit_tail(&path, 0).expect("the audit is readable at limit zero");
            assert!(zero.lines.is_empty());
            assert_eq!(zero.truncated, count > 0);
        }
    }

    #[test]
    fn the_audit_tail_counts_interspersed_nonblank_lines() {
        let fixture = fixture("panel-audit-tail-interspersed-blanks", None);
        let path = fixture.config.data.join("events.jsonl");
        let mut text = String::new();
        for id in 0..250 {
            text.push_str(&format!(
                "{}\n",
                json!({"id": id, "padding": "x".repeat(600)})
            ));
            text.push_str(&" \t\n".repeat(4));
        }
        fs::write(&path, text).expect("the interspersed-blank fixture is written");

        let tail = read_audit_tail(&path, 200).expect("the audit is readable");
        let expected: Vec<Value> = (50..250)
            .map(|id| json!({"id": id, "padding": "x".repeat(600)}))
            .collect();
        assert_eq!(tail.lines, expected);
        assert!(tail.truncated);
    }

    #[test]
    fn the_audit_tail_preserves_malformed_and_unterminated_entries() {
        let fixture = fixture("panel-audit-tail-malformed-unterminated", None);
        let path = fixture.config.data.join("events.jsonl");

        for older in [false, true] {
            let mut text = String::new();
            if older {
                text.push_str("{\"id\":0}\n");
            }
            text.push_str("  damaged audit  \n");
            text.push_str(&"\n".repeat(65_536));
            text.push_str("{\"id\":2}");
            fs::write(&path, text).expect("the malformed and unterminated fixture is written");

            let tail = read_audit_tail(&path, 2).expect("the audit is readable");
            assert_eq!(
                tail.lines,
                vec![json!("  damaged audit  "), json!({"id": 2})]
            );
            assert_eq!(tail.truncated, older);
        }
    }

    #[test]
    fn the_audit_tail_is_bounded_and_reports_the_cut() {
        let fixture = fixture("panel-audit-tail", None);
        let path = fixture.config.data.join("events.jsonl");

        let tail = read_audit_tail(&path, 200).expect("a missing audit is an empty record");
        assert!(tail.lines.is_empty());
        assert!(!tail.truncated);

        fs::write(&path, b"").expect("the empty audit fixture is written");
        for limit in [200, 0] {
            let tail = read_audit_tail(&path, limit).expect("an empty audit is readable");
            assert!(tail.lines.is_empty());
            assert!(!tail.truncated);
        }

        // A file larger than the first read window: the reader must find the tail without parsing
        // the whole file, and it must know the lines before it are real.
        let mut text = String::new();
        for index in 0..5_000u64 {
            text.push_str(&format!(
                "{{\"id\":{index},\"event\":\"begin\",\"tool\":\"host.facts\"}}\n"
            ));
        }
        fs::write(&path, &text).expect("the audit fixture is written");
        let tail = read_audit_tail(&path, 200).expect("the audit is readable");
        assert_eq!(tail.lines.len(), 200);
        assert!(tail.truncated);
        assert_eq!(tail.lines[0]["id"], json!(4_800));
        assert_eq!(tail.lines[199]["id"], json!(4_999));

        // Exactly the bound is not a cut: the page must not say older lines are missing when none
        // are.
        let text: String = (0..200u64)
            .map(|index| {
                format!("{{\"id\":{index},\"event\":\"begin\",\"tool\":\"host.facts\"}}\n")
            })
            .collect();
        fs::write(&path, text).expect("the exact-bound fixture is written");
        let tail = read_audit_tail(&path, 200).expect("the audit is readable");
        assert_eq!(tail.lines.len(), 200);
        assert!(!tail.truncated);
        assert_eq!(tail.lines[0]["id"], json!(0));
    }

    #[tokio::test]
    async fn panel_reads_refuse_a_non_loopback_peer() {
        let fixture = fixture("panel-rust-non-loopback", None);
        let app = fixture.app();
        let remote = SocketAddr::from(([203, 0, 113, 10], 40_123));

        let mut request = get("/api/panel", None);
        request.extensions_mut().insert(ConnectInfo(remote));
        let (status, answer) = send(app.clone(), request).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(
            answer,
            json!({ "error": "loopback_only" }),
            "the panel read carries this boot's token, so a remote peer gets no answer"
        );

        let mut request = Request::builder()
            .method("POST")
            .uri("/panel/enroll")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(
                "console_url=http%3A%2F%2F127.0.0.1%3A1&code=a&panel_token=b",
            ))
            .expect("the request builds");
        request.extensions_mut().insert(ConnectInfo(remote));
        let (status, answer) = send(app, request).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(answer, json!({ "error": "loopback_only" }));
    }

    #[tokio::test]
    async fn the_panel_enroll_form_redirects_with_the_outcome() {
        let fixture = fixture("panel-form-enroll", None);
        let console = MockConsole::start().await;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("a client that leaves the redirect visible");
        let server = PanelServer::start(fixture.app()).await;
        let token = served_token(&client, &server).await;
        let code = "a".repeat(64);

        // A form with the wrong hidden token must not reach the console.
        let wrong = format!(
            "{}{}",
            if token.starts_with('0') { '1' } else { '0' },
            &token[1..]
        );
        let response = client
            .post(format!("{}/panel/enroll", server.base_url))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(format!(
                "console_url={}&code={code}&panel_token={wrong}",
                console.base_url
            ))
            .send()
            .await
            .expect("the device answers");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert!(
            console.requests().is_empty(),
            "a form without this boot's token writes nothing and sends nothing"
        );

        let response = client
            .post(format!("{}/panel/enroll", server.base_url))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(format!(
                "console_url={}&code={code}&panel_token={token}",
                console.base_url
            ))
            .send()
            .await
            .expect("the device answers");
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            response
                .headers()
                .get(header::LOCATION)
                .and_then(|value| value.to_str().ok()),
            Some("/console-app?enrolled=1")
        );
        assert_eq!(console.requests().len(), 1, "the real enrollment ran");

        // A second enrollment is a conflict until the form's force box is ticked; the redirect says
        // which code the page should explain.
        let response = client
            .post(format!("{}/panel/enroll", server.base_url))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(format!(
                "console_url={}&code={}&panel_token={token}",
                console.base_url,
                "b".repeat(64)
            ))
            .send()
            .await
            .expect("the device answers");
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            response
                .headers()
                .get(header::LOCATION)
                .and_then(|value| value.to_str().ok()),
            Some("/console-app?error=token_conflict")
        );

        // The force checkbox is a form field, not a JSON boolean: `on` must reach `enroll`'s force.
        let response = client
            .post(format!("{}/panel/enroll", server.base_url))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(format!(
                "console_url={}&code={}&force=on&allow_plaintext=on&panel_token={token}",
                console.base_url,
                "c".repeat(64)
            ))
            .send()
            .await
            .expect("the device answers");
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            response
                .headers()
                .get(header::LOCATION)
                .and_then(|value| value.to_str().ok()),
            Some("/console-app?enrolled=1"),
            "force rotates the existing enrollment"
        );
        assert_eq!(
            console.requests().len(),
            2,
            "the checked boxes reach the real enrollment"
        );

        // A field the form needs but did not carry is still a redirect, so the page can explain it.
        let response = client
            .post(format!("{}/panel/enroll", server.base_url))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(format!("panel_token={token}"))
            .send()
            .await
            .expect("the device answers");
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            response
                .headers()
                .get(header::LOCATION)
                .and_then(|value| value.to_str().ok()),
            Some("/console-app?error=usage")
        );
        assert_eq!(
            console.requests().len(),
            2,
            "an incomplete form never reaches the console"
        );
    }

    // ---- M0-T2: device ops read seam ----

    /// The env gate is process-wide; the tests that flip it hold this async lock for the whole
    /// window, so no synchronous guard is held across a request's await.
    static OPS_ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    struct OpsEnvGuard;

    impl Drop for OpsEnvGuard {
        fn drop(&mut self) {
            std::env::remove_var("SUMMRISE_OPS_STREAM");
        }
    }

    /// The four keys T1 added; with the gate off they must be absent from every row.
    const OPS_ROW_KEYS: [&str; 4] = ["run", "call", "txn", "actor"];

    #[tokio::test]
    async fn the_ops_frame_route_is_registered_and_dispatches_the_e6_empty_state() {
        let fixture = fixture("ops-frame-route", None);
        let client = client();
        let server = PanelServer::start(fixture.app()).await;
        let token = served_token(&client, &server).await;

        let anonymous = client
            .get(format!("{}/ops/frame", server.base_url))
            .send()
            .await
            .expect("the route is registered");
        assert_eq!(anonymous.status(), StatusCode::FORBIDDEN);

        let response = client
            .get(format!("{}/ops/frame", server.base_url))
            .header("x-summrise-panel", &token)
            .send()
            .await
            .expect("the route dispatches");
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body: Value = serde_json::from_str(&response.text().await.unwrap()).unwrap();
        assert_eq!(body["error"], json!("E6-no-managed-chrome"));
        assert!(body["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains("no-managed-chrome")));
    }

    #[test]
    fn the_frame_plane_opens_on_every_rollout_stage_but_not_when_off() {
        for value in ["on", "local", "relay"] {
            assert!(
                ops_frames_enabled_for(Some(value)),
                "{value} must open frames"
            );
            assert!(
                OpsStreamMode::parse(Some(value)).opens_frames(),
                "{value} must open frames through the mode"
            );
        }
        for value in [
            None,
            Some(""),
            Some("off"),
            Some("OFF"),
            Some("shadow"),
            Some("1"),
            Some(" LOCAL "),
            Some("ON"),
        ] {
            assert!(!ops_frames_enabled_for(value), "{value:?} must stay off");
            assert!(
                !OpsStreamMode::parse(value).opens_frames(),
                "{value:?} must stay off through the mode"
            );
        }
    }

    #[tokio::test]
    async fn the_ops_frames_route_is_503_when_the_flag_is_off_and_open_when_local() {
        let _guard = OPS_ENV_LOCK.lock().await;
        // The flag is process-wide and this test flips it repeatedly; the guard restores it on
        // unwind too, so a failed assertion cannot leak `SUMMRISE_OPS_STREAM` into later tests.
        // Declared after `_guard`, it drops before the lock is released.
        let _env = OpsEnvGuard;
        let fixture = fixture("ops-frames-route", None);
        let client = client();
        let server = PanelServer::start(fixture.app()).await;
        let token = served_token(&client, &server).await;

        // Neither this boot's panel token nor a verifiable console grant: refused before the
        // stream flag is consulted, with the same generic answer whichever check failed.
        let anonymous = client
            .get(format!("{}/ops/frames?target=t1", server.base_url))
            .send()
            .await
            .expect("the route is registered");
        assert_eq!(anonymous.status(), StatusCode::FORBIDDEN);
        let body: Value = serde_json::from_str(&anonymous.text().await.unwrap()).unwrap();
        assert_eq!(body["error"], json!("unauthorized"));
        let unverifiable = client
            .get(format!("{}/ops/frames?target=t1", server.base_url))
            .header("x-summrise-console-grant", "{}")
            .send()
            .await
            .expect("the route is registered");
        assert_eq!(unverifiable.status(), StatusCode::FORBIDDEN);

        std::env::set_var("SUMMRISE_OPS_STREAM", "off");
        let off = client
            .get(format!("{}/ops/frames?target=t1", server.base_url))
            .header("x-summrise-panel", &token)
            .send()
            .await
            .expect("the route is registered");
        assert_eq!(off.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body: Value = serde_json::from_str(&off.text().await.unwrap()).unwrap();
        assert_eq!(body["error"], json!("ops_disabled"));

        // `shadow`, `OFF` and malformed values are the same off state; `relay` is out of O1 and
        // changes none of this route's bytes.
        for value in ["OFF", "shadow", "", " LOCAL ", "ON", "bogus", "relay=local"] {
            std::env::set_var("SUMMRISE_OPS_STREAM", value);
            let refused = client
                .get(format!("{}/ops/frames?target=t1", server.base_url))
                .header("x-summrise-panel", &token)
                .send()
                .await
                .expect("the off-class answer");
            assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE, "{value}");
            let body: Value = serde_json::from_str(&refused.text().await.unwrap()).unwrap();
            assert_eq!(body["error"], json!("ops_disabled"), "{value}");
        }

        std::env::set_var("SUMMRISE_OPS_STREAM", "local");
        let on = client
            .get(format!("{}/ops/frames?target=t1", server.base_url))
            .header("x-summrise-panel", &token)
            .send()
            .await
            .expect("the route dispatches");
        assert_eq!(on.status(), StatusCode::NOT_IMPLEMENTED);
        let body: Value = serde_json::from_str(&on.text().await.unwrap()).unwrap();
        assert_eq!(body["error"], json!("upgrade_required"));
        std::env::remove_var("SUMMRISE_OPS_STREAM");
    }
}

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
use axum::extract::{ConnectInfo, Form, Query, RawQuery, State};
use axum::http::{header, HeaderMap, StatusCode};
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

mod access;
mod app_state;
mod audit_query;
mod connect;
mod events_local;
mod gate;
mod group;
mod group_client;
mod group_hostless;
mod journal_read;
mod local_entry;
mod local_mcp;
#[cfg(test)]
mod loopback;
mod observe;
mod operator;
mod panel_audit;
mod panel_aux;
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
mod readiness;
mod reads;
mod serve;
mod session_api;
mod status_wire;
mod tasks;
mod token_file;
mod txn_facts;
mod update_ops;

use connect::{local_connect, rotate_install_token};
use journal_read::journal_read_api;
use local_entry::{local_health, local_not_found, local_session};
use local_mcp::local_mcp_call;
#[cfg(test)]
pub(crate) use loopback::LOOPBACK_ROUTES;
use observe::{group_observe, group_tasks, local_observe};
pub(crate) use panel_audit::panel_call_end;
use panel_aux::panel_update;
use panel_call::{panel_call_begin, panel_not_audited, publish_panel_call};
use panel_call_error::PanelCallError;
use panel_facts::panel_facts;
use panel_reads::{panel_ops_api, panel_workspace_api};
use panel_run::{panel_run, panel_session_end, panel_txns};
use panel_session::{panel_session_known, work_session_id, PANEL_TXN_ABORT_REASON};
pub use serve::serve;
use status_wire::{
    error_response, unauthorized, AuthorizeRequest, DecisionDto, DegradedHealth, Health,
    HelperRegistration, Status,
};
#[cfg(test)]
pub(crate) const PANEL_TOKEN_HEADER: &str = "x-summrise-panel";
use tasks::{local_task_detail, local_tasks};
#[cfg(test)]
use token_file::parse_token_file;
use token_file::{bearer_token, constant_time_eq, decode_hex_32, load_token};
use txn_facts::txn_facts;
use update_ops::{local_rollback, local_update_state};
pub(crate) mod router;

pub(crate) use app_state::AppState;

use panel_txn::{panel_snapshot, panel_txn_abort};
use readiness::readiness;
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

async fn health(State(app): State<AppState>) -> Response {
    // Read the broker before the store: this await is bounded (400 ms for a live broker, 2 s for a
    // cold start) and its failure is data, not an error. The store still decides readiness below.
    let browse = app.browser.broker_health().await;
    let state = app.store.load();
    let state_error = state.as_ref().err().map(|error| error.to_string());
    let (code, degraded) = readiness(state_error.as_deref(), crate::node::pin_persist_degraded());
    if let Some(degraded) = degraded {
        match &state {
            Err(error) => eprintln!("summrise-device: /api/health is degraded: {error}"),
            Ok(_) => eprintln!(
                "summrise-device: /api/health is degraded: {}",
                degraded.reason
            ),
        }
        return (code, Json(degraded)).into_response();
    }
    Json(Health {
        status: "ok",
        version: app.release.version.clone(),
        channel: app.release.channel.clone(),
        pid: std::process::id(),
        role: app.role.as_str(),
        scope: "local",
        txns_working: app.txns.working_count(),
        txns_max: MAX_OPEN_TXNS,
        browse,
    })
    .into_response()
}

/// The document the tray was written against.
///
/// The desktop tray polls this path every 30 s and hands the
/// raw body to the shell policy's `refreshTrayHealth`, so the shape here is that policy's contract,
/// not this file's taste: `release`, `uptime_secs` and `live_sessions` are read by its committed
/// wasm, and the identity fields `Health` already publishes are kept so one document describes the
/// device. `cpu_pct`/`mem_pct` are deliberately absent: the legacy agent sampled them, this process
/// has no sampler, and a number invented here would be worse than the field the policy keeps.
///
/// Readiness, like `/api/health`: a device that cannot read its state document cannot count its
/// sessions or date its start, and a tray must not print a version from a refusal.
async fn status(State(app): State<AppState>) -> Response {
    let state = app.store.load();
    let state_error = state.as_ref().err().map(|error| error.to_string());
    let (code, degraded) = readiness(state_error.as_deref(), crate::node::pin_persist_degraded());
    if let Some(degraded) = degraded {
        match &state {
            Err(error) => eprintln!("summrise-device: /api/status is degraded: {error}"),
            Ok(_) => eprintln!(
                "summrise-device: /api/status is degraded: {}",
                degraded.reason
            ),
        }
        return (code, Json(degraded)).into_response();
    }
    let state = state.expect("a ready readiness means the store loaded");
    Json(Status {
        status: "ok",
        version: app.release.version.clone(),
        channel: app.release.channel.clone(),
        pid: std::process::id(),
        role: app.role.as_str(),
        scope: "local",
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
    .into_response()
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

/// The AI workspace's optional Session selection and bounded event page.
#[derive(Deserialize)]
struct WorkspaceQuery {
    session: Option<String>,
    limit: Option<u64>,
}

/// `GET /api/terminal`: the live terminal sessions, read-only, for the panel's list.
async fn panel_terminal(State(app): State<AppState>) -> Response {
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
    Json(serde_json::json!({ "sessions": sessions })).into_response()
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
    // The observation dependencies the last router built on this thread (group unit tests use
    // them without racing the process-level slot against other tests).
    pub(crate) static PANEL_TEST_OBSERVE: std::cell::RefCell<Option<Arc<crate::observe::ObserveDeps>>> =
        const { std::cell::RefCell::new(None) };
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
pub(crate) mod tests {
    use super::*;

    use crate::http::panel_call::panel_transaction;
    use crate::http::panel_reads::panel_ops_query;
    use crate::http::reads::read_audit_tail;

    use std::fs;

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
            hub_origin: None,
            mesh_broker: None,
            mesh_relay: None,
            mesh_stun: None,
            mesh_broker_pin: None,
            mesh_broker_pin_next: None,
            mesh_broker_allow_insecure: false,
            role: crate::config::RoleConfig::default(),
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
        pub(crate) fn app_with_bus(&self, bus: Option<Arc<summrise_bus::Bus>>) -> Router {
            router::test_gate_compat(
                router::router_with(
                    &self.config,
                    self.store.clone(),
                    terminal::Limits::default(),
                    None,
                    None,
                    restart::none(),
                    Arc::new(PluginHost::load(&self.config.data)),
                    bus,
                    "test",
                )
                .0,
            )
        }

        /// The router and the transaction registry it shares with its MCP service, for the test
        /// that reads a panel transaction's record after the page's calls.
        fn app_and_txns(&self) -> (Router, Arc<crate::txns::TxnRegistry>) {
            let (app, _browser, txns, _runs, _server) = router::router_with(
                &self.config,
                self.store.clone(),
                terminal::Limits::default(),
                None,
                None,
                restart::none(),
                Arc::new(PluginHost::load(&self.config.data)),
                None,
                "test",
            );
            (router::test_gate_compat(app), txns)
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
            let (app, browser, txns, runs, _server) = router::router_with_browser(
                &self.config,
                self.store.clone(),
                terminal::Limits::default(),
                None,
                None,
                restart::none(),
                Arc::new(PluginHost::load(&self.config.data)),
                None,
                "test",
                Some(browser),
                None,
                None,
            );
            (router::test_gate_compat(app), browser, txns, runs)
        }

        /// The same router with a helper identity, for the registration test.
        fn app_with_helper(&self, helper: Arc<crate::helper::Helper>) -> Router {
            self.app_with(Some(helper), restart::none())
        }

        /// The one place the router arguments are listed; a new dependency is one edit.
        fn app_with(
            &self,
            helper: Option<Arc<crate::helper::Helper>>,
            restart: crate::restart::Hook,
        ) -> Router {
            router::test_gate_compat(
                router::router_with(
                    &self.config,
                    self.store.clone(),
                    terminal::Limits::default(),
                    None,
                    helper,
                    restart,
                    Arc::new(PluginHost::load(&self.config.data)),
                    None,
                    "test",
                )
                .0,
            )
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
                let operator = crate::operator::OperatorState::load(&self.fixture.config.data);
                let server = Arc::new(crate::mcp::DeviceServer::new(
                    &self.fixture.config,
                    terminal::Limits::default(),
                ));
                AppState {
                    token: Arc::new(std::sync::Mutex::new(None)),
                    token_file: self.fixture.config.token_file.clone(),
                    store: self.fixture.store.clone(),
                    release: self.fixture.config.release(),
                    helper: None,
                    data: self.fixture.config.data.clone(),
                    files_root: self.fixture.config.files_root.clone(),
                    port: 0,
                    role: crate::config::Role::Node,
                    hub_origin: None,
                    boot: 1,
                    audit: Arc::new(crate::mcp::Audit::new(&self.fixture.config.data)),
                    calls: Arc::new(crate::mcp::RecentCalls::new()),
                    operator,
                    server,
                    supervised: false,
                    restart: restart::none(),
                    terminal: self.terminal.clone(),
                    browser: Arc::new(browser::BrowserRegistry::new(
                        &self.fixture.config.data,
                        &self.fixture.config.install,
                    )),
                    txns: self.txns.clone(),
                    runs: Arc::new(capabilities::runs::Runs::new(
                        &self.fixture.config.data,
                        &self.fixture.config.files_root,
                    )),
                    observe: Arc::new(crate::observe::ObservationHub::new()),
                    baselines: Arc::new(Baselines::new()),
                    group_dial: crate::mesh::DialSlot::new(),
                    bus: None,
                }
            }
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

            // Loopback is the proof: the same read succeeds with a loopback Host and no token.
            let (status, value) =
                send(fixture.app.clone(), peer(get("/api/panel/txns", None))).await;
            assert_eq!(status, StatusCode::OK, "{value}");
            // A public Host forwarded to the local port is refused (421).
            let mut foreign = get("/api/panel/txns", None);
            foreign.headers_mut().insert(
                header::HOST,
                "console.example".parse().expect("a foreign host"),
            );
            let (status, value) = send(fixture.app.clone(), foreign).await;
            assert_eq!(status, StatusCode::MISDIRECTED_REQUEST, "{value}");
            assert_eq!(value["error"], "host_not_allowed");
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
        async fn panel_snapshot_serves_loopback_and_refuses_remote_peers() {
            let fixture = RouteFixture::new("panel-snapshot-auth").await;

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
        async fn panel_terminal_serves_loopback_and_refuses_remote_peers() {
            let fixture = RouteFixture::new("panel-terminal-auth").await;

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
        fn assert_abort_confirm_page(html: &str, id: &TxnId) {
            assert!(html.starts_with("<!DOCTYPE html>"), "{html}");
            assert!(html.contains("Abort this transaction?"), "{html}");
            assert!(
                html.contains(&format!(r#"action="/api/panel/txns/{id}/abort""#)),
                "{html}"
            );
            assert!(html.contains(r#"name="confirm" value="yes""#), "{html}");
            assert!(
                !html.contains("panel_token"),
                "the confirmation carries no token: the local gate is the proof: {html}"
            );
            assert!(html.contains(r#"href="/#activity""#), "{html}");
            assert!(html.contains(r#"href="/""#), "{html}");
        }

        #[tokio::test]
        async fn panel_txn_abort_rejects_remote_cross_origin_and_foreign_host_without_changes() {
            let fixture = RouteFixture::new("panel-txn-abort-denied").await;
            let id = fixture.working("keep working", None);
            let before = fixture.audit().len();

            let assert_working = |fixture: &RouteFixture| {
                assert_eq!(
                    fixture.txns.get(&id).expect("the record remains").state(),
                    TxnState::Working
                );
                assert_eq!(
                    fixture.audit().len(),
                    before,
                    "a refused abort writes no audit"
                );
            };

            // A remote peer: closed JSON refusal before any page or change.
            let mut remote = abort_form_with(&id, None, true);
            remote
                .extensions_mut()
                .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 11], 23_456))));
            let (status, value) = send(fixture.app.clone(), remote).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert_eq!(value["error"], "loopback_only");
            assert_working(&fixture);

            // A cross-site form post: no local Origin and no same-origin fetch metadata.
            let mut cross_site = abort_form_with(&id, None, true);
            cross_site.headers_mut().insert(
                header::ORIGIN,
                "http://evil.example".parse().expect("a foreign origin"),
            );
            let (status, value) = send(fixture.app.clone(), cross_site).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert_eq!(value["error"], "origin_not_allowed");
            assert_working(&fixture);

            // A public Host forwarded to the local port.
            let mut foreign = abort_form_with(&id, None, true);
            foreign.headers_mut().insert(
                header::HOST,
                "console.example".parse().expect("a foreign host"),
            );
            let (status, value) = send(fixture.app.clone(), foreign).await;
            assert_eq!(status, StatusCode::MISDIRECTED_REQUEST);
            assert_eq!(value["error"], "host_not_allowed");
            assert_working(&fixture);
        }

        #[tokio::test]
        async fn panel_txn_abort_asks_before_it_ends_and_answers_a_page() {
            let fixture = RouteFixture::new("panel-txn-abort-ok").await;
            let id = fixture.working("recover this work", None);
            let before = fixture.audit().len();

            let ask = abort_form(&id, None);
            let (status, html) = send_raw(fixture.app.clone(), ask).await;
            assert_eq!(status, StatusCode::OK, "{html}");
            assert_abort_confirm_page(&html, &id);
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

            let confirm = abort_form_with(&id, None, true);
            let (status, html) = send_raw(fixture.app.clone(), confirm).await;
            assert_eq!(status, StatusCode::OK, "{html}");
            assert!(html.starts_with("<!DOCTYPE html>"), "{html}");
            assert!(html.contains("Transaction aborted"), "{html}");
            assert!(html.contains(id.as_str()), "{html}");
            assert!(html.contains("ended from the device panel"), "{html}");
            assert!(html.contains(r#"href="/#activity""#), "{html}");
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
        async fn panel_txn_abort_accepts_a_formless_same_origin_ask() {
            let fixture = RouteFixture::new("panel-txn-abort-header").await;
            let id = fixture.working("header authorized work", None);
            let request = Request::builder()
                .method("POST")
                .uri(format!("/api/panel/txns/{id}/abort"))
                .body(Body::empty())
                .expect("the formless ask builds");

            let (status, html) = send_raw(fixture.app.clone(), peer(request)).await;
            assert_eq!(status, StatusCode::OK, "{html}");
            assert_abort_confirm_page(&html, &id);
            assert_eq!(fixture.txns.working_count(), 1, "the ask ends nothing");

            let (status, html) =
                send_raw(fixture.app.clone(), abort_form_with(&id, None, true)).await;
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
                let (status, html) = send_raw(fixture.app.clone(), abort_form(&id, None)).await;
                assert_eq!(status, expected_status, "{html}");
                assert!(html.starts_with("<!DOCTYPE html>"), "{html}");
                assert!(html.contains(expected_sentence), "{html}");
                assert!(html.contains(r#"href="/#activity""#), "{html}");
                assert_eq!(
                    fixture.audit().len(),
                    before,
                    "an absent target writes no abort audit"
                );
            }
        }

        #[tokio::test]
        async fn panel_session_end_refuses_remote_cross_origin_and_foreign_host_without_mutation() {
            let fixture = RouteFixture::new("panel-session-end-auth").await;
            let id = fixture.working("must remain working", Some("session-a"));
            let before = fixture.audit().len();
            let path = "/api/panel/session/session-a/end".to_owned();

            let assert_working = |fixture: &RouteFixture| {
                assert_eq!(
                    fixture.txns.get(&id).expect("record remains").state(),
                    TxnState::Working
                );
                assert_eq!(fixture.audit().len(), before);
            };

            // A remote peer is refused before the handler.
            let mut remote = fixture.request("POST", &path, None);
            remote
                .extensions_mut()
                .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 10], 23_456))));
            let (status, value) = send(fixture.app.clone(), remote).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{value}");
            assert_eq!(value["error"], "loopback_only");
            assert_working(&fixture);

            // A cross-site post carries no local Origin.
            let mut cross_site = fixture.request("POST", &path, None);
            cross_site.headers_mut().insert(
                header::ORIGIN,
                "http://evil.example".parse().expect("a foreign origin"),
            );
            let (status, value) = send(fixture.app.clone(), cross_site).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{value}");
            assert_eq!(value["error"], "origin_not_allowed");
            assert_working(&fixture);

            // A public Host forwarded to the local port.
            let mut foreign = fixture.request("POST", &path, None);
            foreign.headers_mut().insert(
                header::HOST,
                "console.example".parse().expect("a foreign host"),
            );
            let (status, value) = send(fixture.app.clone(), foreign).await;
            assert_eq!(status, StatusCode::MISDIRECTED_REQUEST, "{value}");
            assert_eq!(value["error"], "host_not_allowed");
            assert_working(&fixture);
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
                .body(Body::from(""))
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
                html.contains(r#"href="/#updates""#),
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
                let operator = crate::operator::OperatorState::load(&fixture.config.data);
                let server = Arc::new(crate::mcp::DeviceServer::new(
                    &fixture.config,
                    terminal::Limits::default(),
                ));
                let app = Arc::new(AppState {
                    token: Arc::new(std::sync::Mutex::new(None)),
                    token_file: fixture.config.token_file.clone(),
                    store: fixture.store.clone(),
                    release: fixture.config.release(),
                    helper: None,
                    data: fixture.config.data.clone(),
                    files_root: fixture.config.files_root.clone(),
                    port: 0,
                    role: crate::config::Role::Node,
                    hub_origin: None,
                    boot: 1,
                    audit: Arc::new(crate::mcp::Audit::new(&fixture.config.data)),
                    calls: Arc::new(crate::mcp::RecentCalls::new()),
                    operator,
                    server,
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
                    runs: Arc::new(capabilities::runs::Runs::new(
                        &fixture.config.data,
                        &fixture.config.files_root,
                    )),
                    observe: Arc::new(crate::observe::ObservationHub::new()),
                    baselines: Arc::new(Baselines::new()),
                    group_dial: crate::mesh::DialSlot::new(),
                    bus: None,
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
        async fn panel_workspace_api_refuses_remote_peers_and_foreign_hosts() {
            let fixture = WorkspaceApiFixture::new("panel-workspace-api-auth").await;

            // Loopback + loopback Host is the proof; no token is required.
            let (status, value) = send(fixture.app.clone(), fixture.request("", None, false)).await;
            assert_eq!(status, StatusCode::OK, "{value}");

            let (status, value) = send(
                fixture.app.clone(),
                fixture.request("", Some(&fixture.token), true),
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{value}");
            assert_eq!(value["error"], "loopback_only");

            let mut foreign = fixture.request("", None, false);
            foreign.headers_mut().insert(
                header::HOST,
                "console.example".parse().expect("a foreign host"),
            );
            let (status, value) = send(fixture.app.clone(), foreign).await;
            assert_eq!(status, StatusCode::MISDIRECTED_REQUEST, "{value}");
            assert_eq!(value["error"], "host_not_allowed");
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
        async fn panel_ops_api_refuses_remote_peers_and_foreign_hosts() {
            let fixture = OpsApiFixture::new("panel-ops-api-auth").await;

            // Loopback + loopback Host is the proof; no token is required.
            let response = send_raw(
                fixture.app.clone(),
                fixture.request("?session=machine", None, false),
            )
            .await;
            assert_eq!(response.0, StatusCode::OK, "{}", response.1);

            let response = send_raw(
                fixture.app.clone(),
                fixture.request("?session=machine", Some(&fixture.token), true),
            )
            .await;
            assert_eq!(response.0, StatusCode::FORBIDDEN, "{}", response.1);
            let value = serde_json::from_str::<Value>(&response.1).unwrap();
            assert_eq!(value["error"], "loopback_only");

            let mut foreign = fixture.request("?session=machine", None, false);
            foreign.headers_mut().insert(
                axum::http::header::HOST,
                "console.example".parse().expect("a foreign host"),
            );
            let response = send_raw(fixture.app.clone(), foreign).await;
            assert_eq!(
                response.0,
                StatusCode::MISDIRECTED_REQUEST,
                "{}",
                response.1
            );
            let value = serde_json::from_str::<Value>(&response.1).unwrap();
            assert_eq!(value["error"], "host_not_allowed");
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

    /// The panel-token argument the route tests stamp on their requests: the local entry has no
    /// panel token (the local gate is the proof), so this is a fixed non-secret placeholder the
    /// tests pass for shape only; the gate ignores it.
    pub(crate) async fn boot_token(_app: Router) -> String {
        "0".repeat(64)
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
    // The tray fetches this path every 30 s and hands the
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
                "role",
                "scope",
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

    #[test]
    fn a_pin_persist_failure_makes_health_degraded_with_a_closed_reason() {
        let (code, degraded) = readiness(None, Some("pin_io"));
        assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE);
        let degraded = degraded.expect("a pin write failure degrades readiness");
        assert_eq!(degraded.status, "degraded");
        assert!(
            degraded.reason.contains("pin: pin_io"),
            "the reason names the closed pin code: {}",
            degraded.reason
        );
        for forbidden in ["abababababababababababababababab", "workspace-pin", "/tmp/"] {
            assert!(
                !degraded.reason.contains(forbidden),
                "the reason names no workspace, epoch or path: {}",
                degraded.reason
            );
        }

        let (code, degraded) = readiness(None, None);
        assert_eq!(code, StatusCode::OK);
        assert!(degraded.is_none(), "a healthy state and pin are 200 ok");

        // A state failure still wins and names the state, exactly as before.
        let (code, degraded) = readiness(Some("state file is corrupt"), Some("pin_io"));
        assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE);
        let degraded = degraded.expect("a state failure degrades readiness");
        assert!(
            degraded.reason.starts_with("state: "),
            "the state failure keeps its own reason: {}",
            degraded.reason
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

    /// A loopback server that serves a router with `ConnectInfo`, as production does: the panel's
    /// handlers read the peer address, and a oneshot router has no address to report.
    struct PanelServer {
        base_url: String,
        _handle: tokio::task::JoinHandle<()>,
    }

    impl PanelServer {
        async fn start(app: Router) -> PanelServer {
            let app = router::test_gate_compat(app);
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

    fn client() -> reqwest::Client {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .expect("a test HTTP client")
    }

    async fn served_token(_client: &reqwest::Client, _server: &PanelServer) -> String {
        "0".repeat(64)
    }

    #[tokio::test]
    async fn the_panel_terminal_operations_need_same_origin_and_work() {
        let fixture = fixture("panel-terminal-ops", None);
        let client = client();
        let server = PanelServer::start(fixture.app()).await;

        // Without same-origin metadata (a cross-site form post): refused before any session.
        let response = client
            .post(format!("{}/api/terminal/create", server.base_url))
            .header("content-type", "application/json")
            .header("sec-fetch-site", "cross-site")
            .body(crate::test_support::pty_create().to_string())
            .send()
            .await
            .expect("the device answers");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        // Same-origin (the browser's Sec-Fetch-Site, no token): a pty, a write, a read and a close.
        let response = client
            .post(format!("{}/api/terminal/create", server.base_url))
            .header("sec-fetch-site", "same-origin")
            .header("content-type", "application/json")
            .body(crate::test_support::pty_create().to_string())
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
                .header("sec-fetch-site", "same-origin")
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
            .body(crate::test_support::pty_create().to_string())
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
                .header("sec-fetch-site", "same-origin")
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
            .body(crate::test_support::pty_create().to_string())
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

        let create = || {
            let client = client.clone();
            let server = &server;
            let token = token.clone();
            async move {
                let response = client
                    .post(format!("{}/api/terminal/create", server.base_url))
                    .header("x-summrise-panel", &token)
                    .header("content-type", "application/json")
                    .body(crate::test_support::pty_create().to_string())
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
        let closed = create().await;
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
        let live = create().await;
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
            .body(crate::test_support::pty_create().to_string())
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

        // A remote peer must not read a command line: the loopback peer gate refuses it.
        let mut remote = get("/api/runs/run-1", None);
        remote
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 10], 23_456))));
        let (status, value) = send(fixture.app(), remote).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{value}");
        assert_eq!(value["error"], "loopback_only");

        let client = client();
        let server = PanelServer::start(fixture.app()).await;
        let answer = client
            .get(format!("{}/api/runs/run-1", server.base_url))
            .send()
            .await
            .expect("the local request runs");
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
    async fn a_non_loopback_peer_cannot_read_the_panel() {
        let fixture = fixture("panel-non-loopback", None);
        let app = fixture.app();
        let remote = SocketAddr::from(([203, 0, 113, 10], 40_123));

        // The local entry's loopback peer gate runs first: a remote caller gets the closed
        // `loopback_only` refusal before any handler (and before any Host/origin question).
        let mut request = get("/api/panel", None);
        request.extensions_mut().insert(ConnectInfo(remote));
        let response = app
            .clone()
            .oneshot(request)
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        // A remote peer is refused for the removed enrollment route too (the peer gate runs
        // before any route lookup, so it cannot even learn whether the path exists).
        let mut request = post("/api/enroll", None, json!({ "code": "a".repeat(64) }));
        request.extensions_mut().insert(ConnectInfo(remote));
        let (status, answer) = send(app.clone(), request).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(answer, json!({ "error": "loopback_only" }));
        // From loopback, the removed enrollment route is the closed local 404 (never a write).
        let (status, answer) = send(
            app,
            post("/api/enroll", None, json!({ "code": "a".repeat(64) })),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
        assert_eq!(answer, json!({ "error": "not_found" }));
        assert!(!fixture.config.data.join("console.json").exists());
        assert!(!fixture.config.data.join("console-token.json").exists());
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
            .body(crate::test_support::pty_create().to_string())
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

        // The removed enrollment route answers the closed local 404.
        let (status, answer) = send(app, post("/panel/enroll", None, json!({}))).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
    }

    /// **THE LOCAL ENTRY'S `/events` FOLLOWS ONLY THIS DEVICE'S JOURNAL, NO SIGN-IN NEEDED.**
    /// The SSE response opens with the preserved snapshot and streams this boot's rows under the
    /// local gate, with this device's own id.
    #[tokio::test]
    async fn local_events_streams_the_devices_own_journal_without_a_sign_in() {
        use futures_util::StreamExt as _;

        let fixture = fixture("local-events", None);
        let bus = Arc::new(
            summrise_bus::Bus::open(&fixture.config.data).expect("the local journal opens"),
        );
        let _ = bus
            .publish("session.opened", json!({ "n": 1 }))
            .expect("a journal row");
        let self_device = crate::identity::load_or_mint(&fixture.config.data)
            .expect("the local identity")
            .public_hex();
        let app = fixture.app_with_bus(Some(bus));
        let answer = app
            .oneshot(
                Request::builder()
                    .uri("/events")
                    .body(Body::empty())
                    .expect("a request"),
            )
            .await
            .expect("the router");
        assert_eq!(answer.status(), StatusCode::OK);
        assert_eq!(
            answer
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok()),
            Some("text/event-stream")
        );
        let mut body = answer.into_body().into_data_stream();
        let mut text = String::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while !text.contains("\"session.opened\"") {
            let chunk = tokio::time::timeout_at(deadline, body.next())
                .await
                .expect("a chunk before the deadline")
                .expect("the local feed stays open")
                .expect("a readable chunk");
            text.push_str(&String::from_utf8_lossy(&chunk));
        }
        assert!(
            text.starts_with("event: snapshot\ndata: {\"lines\":[],\"running\":[]}\n\n"),
            "the snapshot opens the local stream: {text}"
        );
        assert!(text.contains("event: device\n"), "{text}");
        assert!(
            text.contains(&format!("\"device\":\"{self_device}\"")),
            "the local row names this device: {text}"
        );
        assert!(
            text.contains("id: ev1."),
            "the row carries a composite id: {text}"
        );
        assert!(!text.contains("event: activity"), "{text}");
        assert!(!text.contains("event: token"), "{text}");
        drop(body);
    }

    /// **THE LOCAL ENTRY'S `/events` WITHOUT A JOURNAL IS THE CLOSED 503**, before any SSE byte
    /// and never a console fallback.
    #[tokio::test]
    async fn local_events_without_a_journal_is_closed_503() {
        let fixture = fixture("local-events-none", None);
        let app = fixture.app_with_bus(None);
        let answer = app
            .oneshot(
                Request::builder()
                    .uri("/events")
                    .body(Body::empty())
                    .expect("a request"),
            )
            .await
            .expect("the router");
        assert_eq!(answer.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = axum::body::to_bytes(answer.into_body(), usize::MAX)
            .await
            .expect("the closed body");
        let body: Value = serde_json::from_slice(&body).expect("closed JSON");
        assert_eq!(body["error"], "entry_upstream_unavailable");
    }
}

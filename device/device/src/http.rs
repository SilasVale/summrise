//! The loopback HTTP surface: health, state, and the authorization decision.
//!
//! Health is deliberately unauthenticated and answers even when the token file is missing: a
//! supervisor and a human need one endpoint that says the process is up before anything else can be
//! trusted. Everything that reads device state or asks for a decision requires the install token,
//! compared over bytes in constant time and never logged.

use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Component, Path, PathBuf};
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

#[cfg(test)]
use summrise_core::Goal;

use crate::activity;
use crate::browse::ops_frames;
use crate::capabilities::{self, browser, files, terminal};
use crate::config::{Config, Release};
use crate::entry;
use crate::files_baseline::{diff_text, Baselines, DiffError};
use crate::helper;
use crate::panel;
use crate::panel_file_diff::project_diff;
use crate::panel_workspace;
use crate::plugins::host::PluginHost;
use crate::restart;
use crate::store::{Store, EVENT_TAIL};
use crate::watchdog;

/// The upper bound on the shutdown drain of accepted `wait: false` workers.
const DRAIN_DEADLINE_MS: u64 = 2_000;

/// Build the API's router. Test-only: production always has a console and a mesh slot to fill.
#[cfg(test)]
pub(crate) fn router(config: &Config, store: Store) -> Router {
    router_with(
        config,
        store,
        terminal::Limits::default(),
        None,
        None,
        None,
        restart::none(),
        Arc::new(PluginHost::load(&config.data)),
        None,
        None,
        "test",
    )
    .0
}

/// A router whose terminal capability uses `limits`. Test-only: an in-process test shortens the
/// write bound instead of waiting the production five seconds.
#[cfg(test)]
pub(crate) fn router_with_limits(
    config: &Config,
    store: Store,
    limits: terminal::Limits,
) -> (Router, Arc<browser::BrowserRegistry>) {
    let (app, browser, _txns, _runs) = router_with(
        config,
        store,
        limits,
        None,
        None,
        None,
        restart::none(),
        Arc::new(PluginHost::load(&config.data)),
        None,
        None,
        "test",
    );
    (app, browser)
}

// The router's dependencies are listed once, here, in the order the features landed; a struct would
// hide the fact that every new capability is one more argument the process owns.
//
// The browser registry is returned beside the router because the run loop, not a request, owns its
// last act: `serve` closes the browser's pages and kills it after the listener stops. Keeping it
// inside the router would make the process exit the only shutdown path, which is the leak this
// return exists to prevent.
#[allow(clippy::too_many_arguments)]
fn router_with(
    config: &Config,
    store: Store,
    limits: terminal::Limits,
    console: Option<crate::console::ConsoleEndpoint>,
    mesh: Option<crate::mesh::MeshLink>,
    helper: Option<Arc<helper::Helper>>,
    restart: restart::Hook,
    plugins: Arc<PluginHost>,
    update_check: Option<Arc<crate::update_check::UpdateChecker>>,
    bus: Option<Arc<summrise_bus::Bus>>,
    txn_boot: &str,
) -> (
    Router,
    Arc<browser::BrowserRegistry>,
    Arc<crate::txns::TxnRegistry>,
    Arc<capabilities::runs::Runs>,
) {
    router_with_browser(
        config,
        store,
        limits,
        console,
        mesh,
        helper,
        restart,
        plugins,
        update_check,
        bus,
        txn_boot,
        None,
        None,
        None,
    )
}

/// The same router with an optional explicit Browser registry. Production always passes `None`;
/// tests use a headless-only registry pinned to a fixture executable. A test may also pin the
/// console-auth facts (device id, root key, C1 flag, replay log) the same way, so a panel
/// principal credential can be verified against a test root; production always passes `None`.
#[allow(clippy::too_many_arguments)]
fn router_with_browser(
    config: &Config,
    store: Store,
    limits: terminal::Limits,
    console: Option<crate::console::ConsoleEndpoint>,
    mesh: Option<crate::mesh::MeshLink>,
    helper: Option<Arc<helper::Helper>>,
    restart: restart::Hook,
    plugins: Arc<PluginHost>,
    update_check: Option<Arc<crate::update_check::UpdateChecker>>,
    bus: Option<Arc<summrise_bus::Bus>>,
    txn_boot: &str,
    browser_override: Option<Arc<browser::BrowserRegistry>>,
    baselines_override: Option<Arc<Baselines>>,
    console_auth_override: Option<crate::ops_console::ConsoleAuth>,
) -> (
    Router,
    Arc<browser::BrowserRegistry>,
    Arc<crate::txns::TxnRegistry>,
    Arc<capabilities::runs::Runs>,
) {
    // The MCP service and the panel share one terminal registry, so a session an MCP client opened
    // is the session the panel lists. `/mcp` is the same secret as `/api/state`: the gate runs before
    // the MCP service sees the request, so an unauthenticated caller cannot even start a handshake.
    // One audit for the process: the MCP service writes it, and the panel shares it so a session
    // opened from the device's own page is in the same file as a call an AI client made.
    let audit = std::sync::Arc::new(crate::mcp::Audit::new(&config.data));
    // ONE baseline store for this boot: the MCP service captures `files.write` before-bytes into
    // it, and the panel reads the same instance when it renders a bounded file diff. A clone is a
    // second handle to one store, never a second store (which would lose every capture). Production
    // always builds it here; a test may inject its own so it can capture into the exact store the
    // router reads without standing up an MCP transaction.
    let baselines = baselines_override.unwrap_or_else(|| Arc::new(Baselines::new()));
    // One nonce log for the process: the MCP service admits console grants, and so does the
    // panel's frame route; a grant admitted by one must not be admitted again by the other.
    let nonces = crate::remote::NonceLog::new();
    // One holder-proof log for the process: a proof admitted at the panel cannot be replayed at
    // the MCP door, whichever transport carried it.
    let principal_replay = crate::principal::ReplayLog::new();
    let (mcp_service, terminal, browser, txns, runs) =
        crate::mcp::service_with_terminal_and_baselines(
            config,
            limits,
            audit.clone(),
            console,
            mesh,
            restart.clone(),
            plugins,
            update_check,
            bus.clone(),
            txn_boot,
            Arc::clone(&baselines),
            nonces.clone(),
            principal_replay.clone(),
        );
    let browser = browser_override.unwrap_or(browser);
    #[cfg(test)]
    PANEL_TEST_TERMINAL.with(|slot| *slot.borrow_mut() = Some(Arc::downgrade(&terminal)));
    if let Some(bus) = &bus {
        let _ = bus.publish("device.started", serde_json::json!({ "port": config.port }));
    }
    let boot = now_ms().max(0) as u64;
    #[cfg(test)]
    PANEL_TEST_BOOT.with(|slot| slot.set(boot));

    let state = AppState {
        token: load_token(&config.token_file),
        store,
        release: config.release(),
        helper,
        data: config.data.clone(),
        files_root: config.files_root.clone(),
        port: config.port,
        panel_token: mint_panel_token(),
        // This process's id, fixed for the life of the router: a transcript cursor names it so a
        // cursor from another boot cannot address rows in this boot's numbering.
        boot,
        audit,
        supervised: config.supervised,
        restart,
        terminal,
        browser: Arc::clone(&browser),
        txns: Arc::clone(&txns),
        baselines,
        bus,
        console_auth: console_auth_override.unwrap_or_else(|| crate::ops_console::ConsoleAuth {
            device_id: crate::identity::peer_id(&config.data).ok().flatten(),
            key: crate::console::pinned_console_key().ok(),
            nonces: nonces.clone(),
            c1_verify: crate::remote::c1_verify_enabled(),
            principal_replay: principal_replay.clone(),
        }),
    };

    // `/mcp` is the same secret as `/api/state`: the gate runs before the MCP service sees the
    // request, so an unauthenticated caller cannot even start a handshake. The body limit is inside
    // the token gate (layers wrap in reverse order of their addition), so an unauthorized caller is
    // refused before its body is collected.
    // The app's restart is one hook: the panel's enrollment and the MCP `host.restart` tool both
    // ask the same closure, so the two paths cannot drift.
    let mcp = Router::new()
        .route_service("/mcp", mcp_service)
        .route_layer(middleware::from_fn(crate::mcp::limit_request_body))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            require_install_token,
        ));

    let app = Router::new()
        // The device's own panel: the surface a person standing at this machine uses, and the only
        // place this boot's panel token is served. Both the page and its snapshot refuse a
        // non-loopback peer, so a reverse proxy in front of 127.0.0.1 cannot turn either into a
        // remote read.
        .route("/", get(local_panel))
        // The same panel, rendered in Rust, one path ahead of the switch: `/` still serves
        // `panel.html` until a later step flips it.
        .route("/panel", get(panel_page))
        // The operations transcript, the old Electron page moved onto the device: the first paint is
        // server-rendered from the panel's bounded audit tail, and `/api/activity` streams the rows
        // after a cursor for the page's one-second poll. Both are loopback-only; the page carries the
        // panel token in its meta tag and the streaming route requires that token in a header.
        .route("/activity", get(activity_page))
        .route("/api/activity", get(activity_api))
        // M0's device-side read seam. `/journal/read` is the loopback-local bounded view of this
        // boot's journal (the console's own relay route stays M0-T4's); `/ops/frame` is a thin
        // delegate that reports the E6 empty state until M1 fills the frame channel. Both use the
        // same loopback + panel-token gate as the transcript, and neither changes a legacy answer.
        .route("/journal/read", get(journal_read_api))
        .route("/ops/frame", get(ops_frame))
        // M1-T4: the real frame plane. `ops_frame` above keeps its M0 E6 answer; this WS route is
        // the device→console publisher (and the loopback viewer's) and stays 503 while the flag is
        // off. The CDP screencast is `browser.cast`, which already drives `Page.startScreencast`.
        .route("/ops/frames", get(ops_frames_ws))
        // The rendered page has no script for enrollment, so the form posts here. The redirect
        // carries the outcome; the page renders it as a banner on the next GET.
        .route("/panel/enroll", post(enroll_from_panel_form))
        // The panel's manual update check: a form POST, loopback plus this boot's panel token. It
        // writes a request file the scheduler consumes; it does not contact the mirror itself.
        .route("/api/panel/update", post(panel_update))
        .route("/api/panel", get(panel_snapshot))
        // The AI workspace's bounded JSON projection: loopback plus this boot's panel token.
        .route("/api/panel/workspace", get(panel_workspace_api))
        // The Operations pane's bounded read: the same session-isolated projection, narrowed to the
        // Task 4 operation families. Loopback and this boot's panel token, like the workspace read.
        .route("/api/panel/ops", get(panel_ops_api))
        // The Files pane's read-only listing: one workspace root, relative paths only, and entries
        // as names/kinds/lengths — no bytes, no shared root and no host path.
        .route("/api/panel/files", get(panel_files_api))
        // The Files pane's read-only, byte-bounded preview of one UTF-8 file. Same loopback/token
        // gate and one workspace root, but it returns a first-bytes window, never a directory page.
        .route("/api/panel/files/preview", get(panel_files_preview_api))
        // The Files pane's read-only, bounded before/after diff of one file, attributed to a work
        // session. Same loopback/token gate and one workspace root; a different session gets the
        // same no-baseline refusal as one with no entry at all.
        .route("/api/panel/files/diff", get(panel_files_diff_api))
        // The panel's Browser controls share the MCP service's registry. Reads may poll; only the
        // four operator actions enter the audit, and none of these routes exposes arbitrary CDP.
        .route("/api/panel/browser", get(panel_browser))
        .route("/api/panel/browser/open", post(panel_browser_open))
        .route("/api/panel/browser/navigate", post(panel_browser_navigate))
        .route("/api/panel/browser/close", post(panel_browser_close))
        .route("/api/panel/browser/stop", post(panel_browser_stop))
        .route("/api/panel/browser/cast", get(panel_browser_cast))
        .route(
            "/api/panel/browser/screenshot",
            get(panel_browser_screenshot),
        )
        .route(
            "/api/panel/browser/cast/stop",
            post(panel_browser_cast_stop),
        )
        // Working transaction details are for the operator at this machine, not public health.
        .route("/api/panel/txns", get(panel_txns))
        // The explicit Owner recovery action: loopback, this boot's panel token, audit before end.
        .route("/api/panel/txns/:id/abort", post(panel_txn_abort))
        // End the selected Session's working record without closing its live resources.
        .route("/api/panel/session/:id/end", post(panel_session_end))
        // One run's facts for the transcript's expand. The journal keeps a capped summary and the
        // runs history keeps no output bodies; this route answers the full command line and the
        // exit facts, and says the byte counts rather than inventing output it does not have.
        .route("/api/runs/:id", get(panel_run))
        // The panel's read-only view of the live terminal sessions: loopback and this boot's panel
        // token, because it names the shell/serial ports a person standing at this machine can reach.
        .route("/api/terminal", get(panel_terminal))
        // The panel's terminal operations: the same PtyRegistry the MCP's terminal.* tools use, so
        // an operator at the machine can create, type into, read and close a session without a
        // console. Loopback plus the panel token, exactly like the enrollment.
        .route("/api/terminal/create", post(panel_terminal_create))
        .route("/api/terminal/:id/write", post(panel_terminal_write))
        .route("/api/terminal/:id/read", get(panel_terminal_read))
        .route("/api/terminal/:id/close", post(panel_terminal_close))
        .route("/api/terminal/:id/resize", post(panel_terminal_resize))
        // The terminal emulator, embedded: the panel's terminal is the same xterm the console uses.
        .route(
            "/panel/xterm.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    PANEL_XTERM_JS,
                )
            }),
        )
        .route(
            "/panel/addon-fit.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    PANEL_XTERM_FIT,
                )
            }),
        )
        .route(
            "/panel/xterm.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    PANEL_XTERM_CSS,
                )
            }),
        )
        // The panel's own terminal glue: create/read/write/resize/close, and nothing else.
        .route(
            "/panel/panel-terminal.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    PANEL_TERMINAL_JS,
                )
            }),
        )
        .route(
            "/panel/panel-workspace.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    PANEL_WORKSPACE_JS,
                )
            }),
        )
        // The panel's enrollment: the page a person is looking at posts the code here. The handler
        // demands a loopback peer and this boot's panel token, and the token exists only in that
        // page, so a request from another origin cannot be made to look like the user's.
        .route("/api/enroll", post(enroll_from_panel))
        .route("/api/health", get(health))
        .route("/api/status", get(status))
        .route("/api/state", get(current_state))
        .route("/api/authorize", post(authorize_request))
        // The per-user helper's registration: a loopback call with the token this boot wrote to
        // `ProgramData`. It is the only route the helper may call, and it only says where to find it.
        .route("/helper", post(register_helper))
        .merge(mcp)
        .with_state(state);

    // C1 (L3033): the device-hosted console page, behind `SUMMRISE_DEVICE_CONSOLE_PAGE=1`.
    // The public entry door already serves this same static page at its root; on the loopback
    // surface it is an opt-in extra under `/console-app`, stamped with this release's version
    // exactly as the door stamps its copy. The nest's inner `/` answers the bare prefix, so the
    // trailing slash is a redirect to it rather than a second page. With the flag off (the
    // default) nothing here is constructed and the route table above is the whole surface,
    // byte for byte.
    let app = if device_console_page_enabled() {
        app.nest(
            "/console-app",
            summrise_console_page::static_router(Arc::new(summrise_console_page::StaticPage::new(
                &config.release().version,
                "",
            ))),
        )
        .route(
            "/console-app/",
            get(|| async { Redirect::permanent("/console-app") }),
        )
    } else {
        app
    };

    (app, browser, txns, runs)
}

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

/// The run loop's last act: a bounded join of accepted `wait: false` workers after the browser is
/// gone and before the served result is returned. Counts only — no id, pid or path — so the one
/// stderr line carries nothing that identifies a run. `serve` is the production caller.
fn shutdown_drain(runs: &Arc<capabilities::runs::Runs>) -> capabilities::runs::DrainSummary {
    let summary = runs.drain_workers(DRAIN_DEADLINE_MS);
    eprintln!(
        "summrise-device: shutdown drain joined={} interrupted={}",
        summary.joined, summary.interrupted
    );
    summary
}

/// Serve the API on `127.0.0.1:<port>` — the loopback interface only, never every interface.
///
/// Binding loopback is the local half of the security model (§9.1): the token makes `Owner` mean
/// something, but only this address keeps the endpoint off the network in the first place.
#[allow(clippy::too_many_arguments)] // one argument per capability the process owns, like `router_with`
pub async fn serve(
    config: Config,
    store: Store,
    console: Option<crate::console::ConsoleEndpoint>,
    mesh: Option<crate::mesh::MeshLink>,
    helper: Option<Arc<helper::Helper>>,
    plugins: Arc<PluginHost>,
    update_check: Option<Arc<crate::update_check::UpdateChecker>>,
    bus: Option<Arc<summrise_bus::Bus>>,
    txn_boot: String,
) -> io::Result<()> {
    // A supervised app restarts through the launcher after the answer reaches the page or the MCP
    // client; a standalone process has no supervisor to bring it back, so its handlers never call
    // this hook. One closure serves both the enrollment and `host.restart`.
    //
    let restart = restart::exit_soon();
    let (app, browser, _txns, runs) = router_with(
        &config,
        store,
        terminal::Limits::default(),
        console,
        mesh,
        helper,
        restart,
        plugins,
        update_check,
        bus,
        txn_boot.as_str(),
    );
    // The restart thread bypasses the async shutdown drain, so the pre-exit step closes every still
    // open run as `interrupted`. The registry exists only after `router_with` returns; arming here
    // also covers the check-update handoff, which calls the same hook directly.
    restart::set_before_exit(Arc::new({
        let runs = Arc::clone(&runs);
        move || {
            let closed = runs.close_open_pending();
            if closed > 0 {
                eprintln!("summrise-device: restart closed {closed} open runs as interrupted");
            }
        }
    }));
    // The public entry door, when `entry.json` (or the `--entry-*` flags) turns it on. With no
    // `public_bind` this reads nothing and binds nothing: the loopback surface below is the whole
    // process. A half-configured or unbindable door is a startup error, never a silent downgrade.
    let _entry = entry::serve_entry(&config)
        .await
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let listener = bind(&config).await?;
    let address = listener.local_addr()?;

    // F5/I4: the supervisor notices an exit, not a hang. This thread is the half of the recovery the
    // app owns: after two missed self-probes the app exits, the supervisor (which owns the child)
    // sees that exit and restarts it. The SCM's failure actions apply to the supervisor, not to this
    // process, and are reached only if the supervisor gives up and exits nonzero.
    watchdog::spawn(address.port());

    eprintln!("summrise-device: listening on http://{address}");
    // ConnectInfo is what lets `/api/panel` tell a caller standing on this machine from one that
    // reached it through something else. Without it every request looks equally local.
    let served = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    // The interactive stop: Ctrl+C lets the run loop call `PluginHost::stop_all` before the process
    // ends. A SCM stop or a kill is outside any process's destructor; the ownership type covers the
    // browser on that path, and the launcher owns the rest.
    .with_graceful_shutdown(shutdown_signal())
    .await;

    // The browser belongs to the app: close its pages (a page releases its own Web Serial handle on
    // teardown) and then kill its tree, before `main` returns and the process exits. On the abrupt
    // paths this call never runs, and the process-group / job-object ownership is what still ends
    // the browser.
    browser.shutdown().await;

    // Accepted workers are the last thing this process owns. The bounded drain closes any still-live
    // pending row `interrupted` before the listener's result is returned; no shutdown waits forever.
    let _summary = shutdown_drain(&runs);
    // Supervisors are device-owned probe loops. The graceful path stops them through the SAME
    // composed pre-exit slot the abrupt path uses; the run registry is not closed a second time.
    restart::stop_supervisors();

    served
}

/// Wait for an orderly stop.
///
/// On Unix, SIGINT and SIGTERM let the run loop stop the plugin children before the process ends. On
/// Windows a service stop is not a console event this process can observe (the launcher owns that
/// lifecycle), and `ctrl_c` can fail on a process with no console: a failure must not mean "stop
/// now", so the future then never completes and the device keeps serving until it is ended.
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut terminate = match signal(SignalKind::terminate()) {
            Ok(terminate) => terminate,
            Err(_) => {
                if tokio::signal::ctrl_c().await.is_err() {
                    std::future::pending::<()>().await;
                }
                return;
            }
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

fn loopback_addr(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, port))
}

/// Every path the loopback router answers, for the disjointness test the entry door runs.
///
/// It is the route table above in path form: a path here is served by the loopback listener with
/// the device's own authority, and the public door must never reach one of them.
#[cfg(test)]
pub(crate) const LOOPBACK_ROUTES: &[&str] = &[
    "/",
    "/panel",
    "/activity",
    "/api/activity",
    "/journal/read",
    "/ops/frame",
    "/ops/frames",
    "/panel/enroll",
    "/api/panel/update",
    "/api/panel",
    "/api/panel/workspace",
    "/api/panel/ops",
    "/api/panel/files",
    "/api/panel/files/preview",
    "/api/panel/files/diff",
    "/api/panel/browser",
    "/api/panel/browser/open",
    "/api/panel/browser/navigate",
    "/api/panel/browser/close",
    "/api/panel/browser/stop",
    "/api/panel/browser/cast",
    "/api/panel/browser/screenshot",
    "/api/panel/browser/cast/stop",
    "/api/panel/txns",
    "/api/panel/txns/:id/abort",
    "/api/panel/session/:id/end",
    "/api/runs/:id",
    "/api/terminal",
    "/api/terminal/create",
    "/api/terminal/:id/write",
    "/api/terminal/:id/read",
    "/api/terminal/:id/close",
    "/api/terminal/:id/resize",
    "/panel/xterm.js",
    "/panel/addon-fit.js",
    "/panel/xterm.css",
    "/panel/panel-terminal.js",
    "/panel/panel-workspace.js",
    "/api/enroll",
    "/api/health",
    "/api/status",
    "/api/state",
    "/api/authorize",
    "/helper",
    "/mcp",
];

async fn bind(config: &Config) -> io::Result<tokio::net::TcpListener> {
    tokio::net::TcpListener::bind(loopback_addr(config.port)).await
}

/// Everything a handler needs: the state file, the token read once at startup, and the release this
/// process was started as (the fact health reports).
#[derive(Clone)]
struct AppState {
    /// The install token, or `None` when the file was missing or unusable. `None` fails closed:
    /// every protected request is 401 until the token file exists and the app is restarted.
    token: Option<[u8; 32]>,
    store: Store,
    /// The release facts from the launcher's argv, or the crate version for a standalone start.
    release: Release,
    /// This boot's helper identity, or `None` when the helper is not in play. The helper is optional
    /// by design: without it the device still serves every tool, it just has no user-session browser.
    helper: Option<Arc<helper::Helper>>,
    /// The data directory enrollment writes `console.json` and `console-token.json` under.
    data: PathBuf,
    /// The sandboxed workspace the panel's Files pane lists. The shared root is deliberately absent:
    /// the panel's V1 listing names one root, so no request can ask for the other.
    files_root: PathBuf,
    /// The port the listener binds. The rendered panel prints the MCP endpoint from it; the page
    /// cannot ask the browser its origin because the page is built before a browser sees it.
    port: u16,
    /// This boot's panel token: 64 lowercase hex, minted once when the router is built. It is served
    /// only in the panel's HTML (a meta tag) and never in `/api/panel`, an error body, or a log line.
    panel_token: String,
    /// This boot's id, minted with the router. `/activity` cursors carry it, so a page left open
    /// across a device restart cannot mistake the new process's row numbering for the old one's.
    boot: u64,
    /// The process's one audit, shared with the MCP service: panel operations are recorded there.
    audit: std::sync::Arc<crate::mcp::Audit>,
    /// Whether the launcher started this process with a verified digest. Only then may a panel
    /// enrollment or `host.restart` restart it: a standalone app that exits would not come back.
    supervised: bool,
    /// What to do after a supervised enrollment wrote the console link, and after `host.restart`
    /// was allowed (the real hook exits after a short delay so the answer reaches the caller first;
    /// tests record the call).
    restart: restart::Hook,
    /// The live terminal sessions, shared with the MCP service: the panel lists the same sessions an
    /// MCP client created, because they are the same machine's terminals.
    terminal: Arc<terminal::PtyRegistry>,
    /// The live Browser registry, shared with the MCP service and retained by the run loop for
    /// shutdown. A panel poll and an MCP call therefore address the same Chrome pages and casts.
    browser: Arc<browser::BrowserRegistry>,
    /// The process's transactions, shared with the MCP service: a panel operation is grouped under
    /// the same record a client's call would be.
    txns: Arc<crate::txns::TxnRegistry>,
    /// The one boot-scoped pre-write baseline store, shared with the MCP service that captures at
    /// the `files.write` seam. The panel's diff handler below reads this same instance, not a
    /// snapshot, so a write made a moment ago is visible to the next diff request.
    baselines: Arc<Baselines>,
    /// The process's event journal, when one opened. A panel operation is a call like any other, so
    /// its pair of `call.*` events goes here too: without it the person standing at the machine
    /// would be the one actor whose work the journal cannot show.
    bus: Option<Arc<summrise_bus::Bus>>,
    /// What `/ops/frames` knows about the console: this device's id, the pinned console key, and the
    /// process's one grant-nonce log.
    console_auth: crate::ops_console::ConsoleAuth,
}

impl AppState {
    /// Whether the request carries the install token, compared in constant time over its bytes.
    fn authorized(&self, headers: &HeaderMap) -> bool {
        let Some(expected) = self.token else {
            return false;
        };
        let Some(presented) = bearer_token(headers) else {
            return false;
        };

        match decode_hex_32(presented) {
            Some(presented) => constant_time_eq(&presented, &expected),
            None => false,
        }
    }

    /// Whether the request carries this boot's panel token, compared in constant time over its
    /// decoded bytes. The token is served only in the loopback HTML, and a cross-site page cannot
    /// read it or set this header without a CORS preflight the device never grants.
    fn panel_authorized(&self, headers: &HeaderMap) -> bool {
        let Some(presented) = headers
            .get(PANEL_TOKEN_HEADER)
            .and_then(|value| value.to_str().ok())
        else {
            return false;
        };

        self.panel_token_matches(presented)
    }

    /// The same comparison for a token that travelled in the enrollment form instead of a header:
    /// an HTML form cannot set a custom header, and a cross-site page cannot read the hidden field.
    fn panel_token_matches(&self, presented: &str) -> bool {
        let Some(presented) = decode_hex_32(presented.trim()) else {
            return false;
        };
        let expected =
            decode_hex_32(&self.panel_token).expect("the panel token is minted as 64 hex");

        constant_time_eq(&presented, &expected)
    }

    /// Whether the request carries a verified C1 principal credential for the panel door.
    ///
    /// The same dual-read `/api/activity` already runs: the credential is the
    /// `x-summrise-principal-credential` header (the bearer form the entry browser door and the
    /// ops door read, never the entry session cookie, whose proof the entry door builds for its
    /// own `page:` audience with its own holder key), verified against exactly this request in
    /// the one pass ([`authorize_page_api`] -> `admit_principal` ->
    /// `verify_with_key_for_request`), against the `panel:<device id>` target, this device's
    /// pinned workspace and the process's shared replay log - so a proof admitted at the panel
    /// cannot be replayed at the MCP door or vice versa. Only a principal admission counts: the
    /// legacy frames-only console grant is not a panel credential. Flag off
    /// (`SUMMRISE_C1_VERIFY` unset) admits nothing here, exactly as at the other doors. No audit
    /// field changes: this check writes no row and the handlers audit as before.
    fn panel_principal_admitted(
        &self,
        headers: &HeaderMap,
        request: &crate::principal::RequestBinding<'_>,
    ) -> bool {
        // No device id (identity unreadable) means this boot cannot name its own panel door:
        // `panel:` is not a target any assertion narrows to, so no principal is admitted. The
        // panel token path does not depend on this and is unaffected.
        let Some(device_id) = self.console_auth.device_id.as_deref() else {
            return false;
        };
        let target = format!("panel:{device_id}");
        let door = self.principal_door(&target);
        matches!(
            authorize_page_api(
                self.console_auth.c1_verify.then_some(&door),
                &self.console_auth,
                headers,
                request,
                now_ms().max(0) as u64,
            ),
            Ok(crate::ops_console::Admission::Principal(_))
        )
    }

    /// The principal door this boot serves for one request target: this device's workspace
    /// pin, the pinned console root key and the process-wide replay log.
    fn principal_door<'a>(&'a self, target: &'a str) -> crate::remote::PrincipalDoor<'a> {
        crate::remote::PrincipalDoor::new(
            target,
            &self.console_auth.principal_replay,
            self.console_auth.key,
        )
    }

    /// The panel gate: this boot's panel token, or a verified principal for this request.
    ///
    /// The token is checked first and short-circuits, so a request carrying both never burns the
    /// holder proof's nonce on a call the token already authorized.
    fn panel_authorized_or_principal(
        &self,
        headers: &HeaderMap,
        request: &crate::principal::RequestBinding<'_>,
    ) -> bool {
        self.panel_authorized(headers) || self.panel_principal_admitted(headers, request)
    }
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

/// `GET /`: the device-local panel, with this boot's panel token in its meta tag.
///
/// Loopback-only by peer address, like `/api/panel`. The page now carries a credential, so a request
/// that reached the listener through something else gets no page rather than the token.
async fn local_panel(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }

    // The same page `/panel` renders, from the same facts: the HTML file is gone, and there is one
    // place a panel section is written.
    Html(panel::page(&panel_facts(&app), None, &app.boot.to_string()).into_string()).into_response()
}

/// The header the panel's script sends the token in. A cross-site page cannot set a custom header
/// without a CORS preflight, and this API never grants one.
const PANEL_TOKEN_HEADER: &str = "x-summrise-panel";

/// The rendered panel's query: the enrollment form's redirect says whether it worked.
#[derive(Deserialize)]
struct PanelQuery {
    enrolled: Option<String>,
    error: Option<String>,
    session: Option<String>,
    /// The first-class view selected by the flat sidebar. Everything else keeps working without it.
    view: Option<String>,
}

/// `GET /panel`: the panel rendered from [`panel::PanelFacts`] instead of `panel.html`.
///
/// The gate is the same one `GET /` uses — a loopback peer, refused with `loopback_only` — because
/// the page carries this boot's token. A failed enrollment comes back here as `?error=<code>` and a
/// successful one as `?enrolled=1`, so the page is always one server-rendered read.
async fn panel_page(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(query): Query<PanelQuery>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }

    let facts = panel_facts(&app);
    let source_boot = app.boot.to_string();
    let view = query.view.as_deref();
    let markup = if let Some(error) = query.error {
        panel::enroll_result_with_view(
            &facts,
            panel::EnrollOutcome::Failed(error),
            query.session.as_deref(),
            view,
            &source_boot,
        )
    } else if query.enrolled.as_deref() == Some("1") {
        panel::enroll_result_with_view(
            &facts,
            panel::EnrollOutcome::Enrolled,
            query.session.as_deref(),
            view,
            &source_boot,
        )
    } else {
        panel::page_with_view(&facts, query.session.as_deref(), view, &source_boot)
    };

    Html(markup.into_string()).into_response()
}

/// The AI workspace's optional Session selection and bounded event page.
#[derive(Deserialize)]
struct WorkspaceQuery {
    session: Option<String>,
    limit: Option<u64>,
}

/// The transcript's query string: the stream's cursor and page size, and the session the document
/// is about. An unknown `txn` parameter is ignored here; transaction expansion is owned by the
/// ledger renderer, not by these two read handlers.
#[derive(Deserialize)]
struct ActivityQuery {
    /// The cursor a poll asks after, `boot.seq`, as the row contract spells it.
    after: Option<String>,
    /// The new-begin page size, clamped to `1..=200`. Late-end updates are outside it.
    limit: Option<u64>,
    /// The session the page is the document of. The selection rule accepts it only when
    /// the record knows it; an id the record does not know names nothing and is said as missing.
    session: Option<String>,
}

/// `GET /activity`: the panel's Activity preset, not a second legacy document.
///
/// Loopback-only by peer address, like the panel: the page carries this boot's panel token, so a
/// request that arrived through something else gets no page and no token. The token is in the page's
/// meta tag only; the view reads it from there. Old bookmarks keep working: a Session named in the
/// query is still honoured as the feed's filter, while the route itself paints the all-cards preset.
/// `/api/activity` is untouched — it still serves the legacy stream contract.
async fn activity_page(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(query): Query<ActivityQuery>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }

    let facts = panel_facts(&app);
    let source_boot = app.boot.to_string();
    let markup = panel::page_with_view(
        &facts,
        query.session.as_deref(),
        Some("activity"),
        &source_boot,
    );
    Html(markup.into_string()).into_response()
}

/// Authorize one page API call: the principal is verified against exactly this request in the
/// door's one pass, then the legacy panel token / grant fallback runs as before.
///
/// The door is the caller's so a test can inject a pinned one; the route builds it from this
/// boot's console facts. `request` is the call being served, never a hash the caller computed.
fn authorize_page_api(
    door: Option<&crate::remote::PrincipalDoor<'_>>,
    auth: &crate::ops_console::ConsoleAuth,
    headers: &HeaderMap,
    request: &crate::principal::RequestBinding<'_>,
    now_ms: u64,
) -> Result<crate::ops_console::Admission, crate::ops_console::Refusal> {
    crate::ops_console::authorize_with_principal(headers, auth, now_ms, door, request)
}

/// The page API request binding for one HTTP call: the method, the request path exactly as the
/// sender wrote it (query included, since that is what it hashed), and the parsed body - which a
/// GET has none of. Nothing else identifies the call.
fn page_api_binding<'a>(method: &'a Method, uri: &'a Uri) -> crate::principal::RequestBinding<'a> {
    page_api_binding_body(method, uri, None)
}

/// The same binding for a call that carries a parsed JSON (or form-fields) body: the holder
/// signs the canonical form of exactly this value, so a proof captured from one call cannot
/// authorize another body at the same path.
fn page_api_binding_body<'a>(
    method: &'a Method,
    uri: &'a Uri,
    body: Option<&'a serde_json::Value>,
) -> crate::principal::RequestBinding<'a> {
    crate::principal::RequestBinding::PageApi {
        method: method.as_str(),
        path: uri
            .path_and_query()
            .map_or_else(|| uri.path(), |path| path.as_str()),
        body,
    }
}

/// `GET /api/activity?after=<boot>.<seq>&limit=<n>`: the transcript's rows for the page's poll.
///
/// Loopback and this boot's panel token, like the other panel reads. Without a cursor the answer is
/// the newest `limit` rows, oldest first, with `more` saying older rows exist. With a cursor,
/// `next` is the greatest begin-`seq` among the new rows (the caller's cursor when none arrived),
/// `limit` bounds the new begins only, and every row whose `end` landed after the cursor is
/// included outside that cap as an update for a running call. A cursor naming another boot is
/// treated as no cursor, so a page open across a restart starts from the newest window instead of
/// answering nothing. `counts` is always the whole window's counts, so the header does not go
/// stale.
async fn activity_api(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<ActivityQuery>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    // The same dual-read as the panel routes: this boot's panel token first, so a request that
    // carries it never verifies (and so never burns) a principal proof; otherwise only a
    // verified C1 principal, bound to exactly this request, is an authority. A proof admitted
    // here cannot be replayed at another door because the replay log is shared across the
    // process. The legacy frames-only console grant is not a panel credential: it belongs to
    // the ops frames door, and no `/api/activity` client presents it. The answer stays the
    // generic `unauthorized` so a caller learns nothing about which check refused it.
    if !app.panel_authorized(&headers) {
        let Some(device_id) = app.console_auth.device_id.as_deref() else {
            return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
        };
        let target = format!("panel:{device_id}");
        let principal = app.principal_door(&target);
        let request = page_api_binding(&method, &uri);
        let admitted = authorize_page_api(
            app.console_auth.c1_verify.then_some(&principal),
            &app.console_auth,
            &headers,
            &request,
            now_ms().max(0) as u64,
        );
        if !matches!(admitted, Ok(crate::ops_console::Admission::Principal(_))) {
            return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
        }
    }

    let facts = activity_facts(&app, None, None);
    let rows = facts
        .audit
        .as_deref()
        .map(|audit| activity::rows(audit, facts.now_ms, facts.boot))
        .unwrap_or_default();
    let after = query.after.as_deref().and_then(|text| {
        activity::parse_cursor(text)
            .filter(|(boot, _)| *boot == facts.boot)
            .map(|(_, seq)| seq)
    });
    let limit = query
        .limit
        .unwrap_or(activity::DEFAULT_LIMIT as u64)
        .clamp(1, activity::MAX_ROWS as u64) as usize;

    let page = activity::page_of(&rows, after, limit, facts.boot, facts.truncated);
    (
        [(header::CONTENT_TYPE, "application/json")],
        ops_wire_json(&page, ops_stream_enabled()),
    )
        .into_response()
}

/// The device-side reading of `SUMMRISE_OPS_STREAM`. One parser drives both decisions so the
/// rollout classes cannot drift apart: `on` opens the additive wire keys and the frame plane;
/// `local` opens only the frame plane (mounting the web workspace is the console lane's choice);
/// `relay` keeps its legacy frame-plane behaviour but gets no new O1 behaviour; unset, empty,
/// `off`, `OFF`, `shadow` and any malformed value are off. Matching is literal — no trimming, no
/// case folding — so no off-path byte can change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpsStreamMode {
    Off,
    Local,
    On,
    Relay,
}

impl OpsStreamMode {
    fn parse(value: Option<&str>) -> Self {
        match value {
            Some("on") => Self::On,
            Some("local") => Self::Local,
            Some("relay") => Self::Relay,
            _ => Self::Off,
        }
    }

    fn opens_wire_keys(self) -> bool {
        matches!(self, Self::On)
    }

    fn opens_frames(self) -> bool {
        matches!(self, Self::On | Self::Local | Self::Relay)
    }
}

/// The legacy wire shape opens only on the literal `on`; unset, empty, `off`, `OFF` and `shadow`
/// all keep the pre-M0 bytes.
fn ops_stream_from(value: Option<&str>) -> bool {
    OpsStreamMode::parse(value).opens_wire_keys()
}

fn ops_stream_enabled() -> bool {
    ops_stream_from(std::env::var("SUMMRISE_OPS_STREAM").ok().as_deref())
}

/// The frame plane opens on every enabled rollout stage (`local` is the stage that adds
/// `/ops/frames`; §10). The wire-shape gate above deliberately stays literal-`on` only, so this
/// separate decision never changes a pre-M0 byte on `/api/activity`.
fn ops_frames_enabled() -> bool {
    ops_frames_enabled_for(std::env::var("SUMMRISE_OPS_STREAM").ok().as_deref())
}

fn ops_frames_enabled_for(value: Option<&str>) -> bool {
    OpsStreamMode::parse(value).opens_frames()
}

/// The device-hosted console page on the loopback surface (C1/L3033): `SUMMRISE_DEVICE_CONSOLE_PAGE=1`
/// mounts the console-page static router under `/console-app`. Literal match, like
/// [`ops_stream_from`]: unset, empty, `0`, `off` and every other value keep the flag-off route
/// table, so no off-path byte can change.
fn device_console_page_enabled_for(value: Option<&str>) -> bool {
    value == Some("1")
}

fn device_console_page_enabled() -> bool {
    device_console_page_enabled_for(
        std::env::var("SUMMRISE_DEVICE_CONSOLE_PAGE")
            .ok()
            .as_deref(),
    )
}

/// The wire page mirrors `ActivityPage`'s declaration order exactly, so the `off` answer is the
/// same byte string the route produced before M0 — not merely the same JSON with sorted keys.
#[derive(Serialize)]
struct OpsWirePage<'a> {
    rows: Vec<OpsWireRow<'a>>,
    next: u64,
    more: bool,
    counts: &'a activity::GroupCounts,
}

/// The pre-M0 row, followed by T1's four optional keys. `off` supplies `None` for all four, so
/// `skip_serializing_if` removes them and the preceding 22 fields serialize in their old order.
#[derive(Serialize)]
struct OpsWireRow<'a> {
    id: u64,
    seq: u64,
    end_seq: Option<u64>,
    at_ms: u64,
    time: &'a str,
    started: &'a str,
    duration_ms: u64,
    running: bool,
    tool: &'a str,
    verb: &'a str,
    group: &'a str,
    decision: &'a str,
    status: &'a str,
    failed: bool,
    caller: &'a str,
    args: &'a str,
    outcome: &'a str,
    error: &'a str,
    run_id: &'a str,
    session: &'a str,
    turn: bool,
    turn_label: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    run: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    call: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    txn: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    actor: Option<&'a activity::ActivityRowActor>,
}

/// Project one bounded activity page onto the wire. Only the four optional keys differ between
/// the two stages; every other field keeps its name, order, and value.
fn ops_wire_json(page: &activity::ActivityPage, ops_stream: bool) -> String {
    let wire = OpsWirePage {
        rows: page
            .rows
            .iter()
            .map(|row| OpsWireRow {
                id: row.id,
                seq: row.seq,
                end_seq: row.end_seq,
                at_ms: row.at_ms,
                time: &row.time,
                started: &row.started,
                duration_ms: row.duration_ms,
                running: row.running,
                tool: &row.tool,
                verb: &row.verb,
                group: &row.group,
                decision: &row.decision,
                status: &row.status,
                failed: row.failed,
                caller: &row.caller,
                args: &row.args,
                outcome: &row.outcome,
                error: &row.error,
                run_id: &row.run_id,
                session: &row.session,
                turn: row.turn,
                turn_label: &row.turn_label,
                run: if ops_stream { row.run.as_deref() } else { None },
                call: if ops_stream {
                    row.call.as_deref()
                } else {
                    None
                },
                txn: if ops_stream { row.txn.as_deref() } else { None },
                actor: if ops_stream { row.actor.as_ref() } else { None },
            })
            .collect(),
        next: page.next,
        more: page.more,
        counts: &page.counts,
    };
    serde_json::to_string(&wire).expect("an activity page serializes")
}

/// The device-local journal window's query: a positive `before` sequence and a bounded `limit`.
///
/// Both are strings so a malformed value is this API's JSON refusal, not axum's plain-text query
/// rejection. The MCP `journal.read` the console relays takes the same two numbers; no new
/// transport is introduced here, and the console's `/journal/read` remains M0-T4's file.
#[derive(Deserialize)]
struct JournalReadQuery {
    before: Option<String>,
    limit: Option<String>,
}

/// `GET /journal/read?before=<seq>&limit=<n>`: this boot's bounded journal rows.
///
/// Loopback plus this boot's panel token, like `/api/activity`. The cap is 200 rows, a missing
/// limit asks for 50, and `before` is the exclusive cursor of a row already drawn. The answer is
/// the capability's own window document (`journal`, `oldest_seq`, `last_seq`, `rows`, `more`),
/// relayed unchanged when the gate is off. With the gate on, the canonical `call` join key is
/// also emitted from the row's own `trace` — additive, never inferred from a payload value.
async fn journal_read_api(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Query(query): Query<JournalReadQuery>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let binding = page_api_binding(&method, &uri);
    if !app.panel_authorized_or_principal(&headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }
    let limit = match query.limit.as_deref() {
        None => 50,
        Some(text) => match text.parse::<usize>() {
            Ok(limit) if (1..=200).contains(&limit) => limit,
            _ => return error_response(StatusCode::BAD_REQUEST, "invalid_limit", None),
        },
    };
    let before = match query.before.as_deref() {
        None => None,
        Some(text) => match text.parse::<u64>() {
            Ok(seq) if seq > 0 => Some(seq),
            _ => return error_response(StatusCode::BAD_REQUEST, "invalid_before", None),
        },
    };
    let mut arguments = serde_json::Map::new();
    arguments.insert("limit".to_owned(), serde_json::json!(limit));
    if let Some(before) = before {
        arguments.insert("before_seq".to_owned(), serde_json::json!(before));
    }
    let text =
        match crate::capabilities::journal::call("journal.read", arguments, app.bus.as_deref()) {
            Ok(text) => text,
            Err(_) => {
                // The capability's refusals never echo caller bytes; neither does this one.
                return error_response(StatusCode::BAD_REQUEST, "journal_read_refused", None);
            }
        };
    let mut window: serde_json::Value = match serde_json::from_str(&text) {
        Ok(window) => window,
        Err(_) => return error_response(StatusCode::BAD_REQUEST, "journal_read_refused", None),
    };
    if ops_stream_enabled() {
        if let Some(rows) = window
            .get_mut("rows")
            .and_then(serde_json::Value::as_array_mut)
        {
            for row in rows.iter_mut() {
                if row.get("call").is_none() {
                    if let Some(call) = row.get("trace").and_then(serde_json::Value::as_str) {
                        row["call"] = serde_json::json!(call);
                    }
                }
            }
        }
    }
    Json(window).into_response()
}

/// `GET /ops/frame`: the frame seam M1 will delegate to. In M0 there is no managed Chrome and no
/// frame transport, so the route exists and dispatches to the closed E6 empty state only. It never
/// touches a legacy route's answer, and it is gated exactly like the other device-local reads.
async fn ops_frame(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let binding = page_api_binding(&method, &uri);
    if !app.panel_authorized_or_principal(&headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }
    let (code, label) = activity::EMPTY_STATE_KEYS[5];
    error_response(
        StatusCode::SERVICE_UNAVAILABLE,
        "E6-no-managed-chrome",
        Some(format!(
            "{code} {label}: the ops frame channel opens in M1, not in M0"
        )),
    )
}

#[derive(Debug, Deserialize)]
struct OpsFramesParams {
    target: Option<String>,
    mode: Option<String>,
}

/// `GET /ops/frames` — the device half of the M1-T4 publisher chain. Loopback + this boot's panel
/// token, like every other device-local read; a viewer without either is refused before the flag is
/// even consulted. When the flag is off the route keeps the exact 503/`ops_disabled` semantics the
/// console gate uses, so flipping it on is the only way any frame leaves the device.
async fn ops_frames_ws(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    _method: Method,
    uri: Uri,
    Query(params): Query<OpsFramesParams>,
    upgrade: Option<WebSocketUpgrade>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let binding = crate::principal::RequestBinding::WsOpen(uri.path());
    if !app.panel_authorized_or_principal(&headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }
    if !ops_frames_enabled() {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "ops_disabled",
            Some("the ops frame channel is off".to_owned()),
        );
    }
    let Some(target) = params.target.as_deref().filter(|target| !target.is_empty()) else {
        return error_response(StatusCode::BAD_REQUEST, "target_required", None);
    };
    if params.mode.as_deref().is_some_and(|mode| mode != "live") {
        return error_response(StatusCode::BAD_REQUEST, "unsupported_mode", None);
    }
    let Some(upgrade) = upgrade else {
        return error_response(
            StatusCode::NOT_IMPLEMENTED,
            "upgrade_required",
            Some("the frame channel is WebSocket-only".to_owned()),
        );
    };
    let target = target.to_owned();
    upgrade
        .protocols(["ops.frames.v1"])
        .on_upgrade(move |mut socket| async move {
            // `browser.cast` owns the one CDP `Page.startScreencast` per target and returns its
            // *cached newest frame immediately*. Calling it from this select loop would therefore
            // never park and would peg a tokio worker per viewer. A parked pump reads that cache at
            // a bounded cadence and sends only changed frames; the viewer awaits a real channel
            // event, and `send().await` gives backpressure when a viewer is slow.
            let mut publisher = ops_frames::FramePublisher::new(1);
            let (mut pump, mut arrivals) = ops_frames::FrameArrivals::channel(16);
            let browser = app.browser.clone();
            let pump_target = target.clone();
            let producer = tokio::spawn(async move {
                pump.run(|| {
                    let browser = browser.clone();
                    let target = pump_target.clone();
                    async move {
                        browser.cast(&target).await.map(|cast| {
                            ops_frames::DeviceFrame::from_cast(&cast)
                        }).map_err(|_| ())
                    }
                })
                .await;
            });
            loop {
                tokio::select! {
                    incoming = socket.recv() => match incoming {
                        Some(Ok(Message::Text(text))) => {
                            let value = serde_json::from_str::<serde_json::Value>(text.as_str())
                                .unwrap_or(serde_json::Value::Null);
                            let control = if value.get("keyframe") == Some(&serde_json::json!(true)) {
                                Some("keyframe")
                            } else if value.get("pause").is_some() {
                                Some("pause")
                            } else {
                                value.get("target").and_then(serde_json::Value::as_str).map(|_| "target")
                            };
                            if let Some(control) = control {
                                // A keyframe request is acknowledged; CDP's next emitted JPEG is an
                                // I-frame. No control echo is published into the frame stream: that
                                // echo was the observed `relay_rejected/frame_malformed`.
                                let ack = serde_json::json!({ "control": control, "applied": true });
                                if socket.send(Message::Text(ack.to_string())).await.is_err() {
                                    break;
                                }
                            }
                        }
                        Some(Ok(Message::Close(_))) | None => break,
                        _ => {}
                    },
                    arrival = arrivals.recv() => match arrival {
                        Some(ops_frames::FrameArrival::Frame(frame)) => {
                            if let Some(value) = publisher.push(&frame) {
                                if socket.send(Message::Text(value.to_string())).await.is_err() {
                                    break;
                                }
                            }
                        }
                        Some(ops_frames::FrameArrival::E6) => {
                            // A missing pack or a dead browser is an E6 empty state, not silence.
                            let e6 = ops_frames::FrameEnvelope::e6().into_value();
                            let _ = socket.send(Message::Text(e6.to_string())).await;
                            break;
                        }
                        None => break, // the producer ended without a labelled frame
                    },
                }
            }
            producer.abort();
        })
        .into_response()
}

/// `GET /api/panel/workspace?session=<id|machine>&limit=<n>`: the AI workspace's JSON projection.
///
/// Loopback and this boot's panel token, like the other panel reads. The event page defaults to
/// fifty calls and clamps to `1..=50`; the projection keeps whole-window counts and says when the
/// audit or the requested page is truncated.
async fn panel_workspace_api(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Query(query): Query<WorkspaceQuery>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let binding = page_api_binding(&method, &uri);
    if !app.panel_authorized_or_principal(&headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }

    let limit = query
        .limit
        .unwrap_or(panel_workspace::WORKSPACE_EVENTS as u64)
        .clamp(1, panel_workspace::WORKSPACE_EVENTS as u64) as usize;
    let facts = panel_facts(&app);
    Json(panel_workspace::project(
        &facts,
        query.session.as_deref(),
        limit,
        &app.boot.to_string(),
    ))
    .into_response()
}

/// `GET /api/panel/ops?session=<id|machine>&limit=<n>`: the bounded Operations view.
///
/// Same gates as `/api/panel/workspace`: a loopback peer and this boot's panel token. The view is a
/// filtered slice of that already session-isolated projection; this handler never re-attributes a
/// row. Only `session` and `limit` are accepted, at most once each, and the page clamps to `1..=50`.
async fn panel_ops_api(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    RawQuery(raw): RawQuery,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let binding = page_api_binding(&method, &uri);
    if !app.panel_authorized_or_principal(&headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }

    let (session, limit) = match panel_ops_query(raw.as_deref()) {
        Ok(query) => query,
        Err(()) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "bad_query",
                Some("the request named an unknown or malformed parameter".to_owned()),
            )
        }
    };
    let limit = limit
        .unwrap_or(crate::panel_ops::OPS_MAX_ROWS as u64)
        .clamp(1, crate::panel_ops::OPS_MAX_ROWS as u64) as usize;
    let facts = panel_facts(&app);
    Json(crate::panel_ops::project(
        &facts,
        session.as_deref(),
        limit,
        &app.boot.to_string(),
    ))
    .into_response()
}

/// The Operations query: `session` and `limit` only, each at most once, both strictly decoded.
/// A duplicate, an unknown key, a malformed escape or a non-numeric limit is refused, not ignored.
fn panel_ops_query(raw: Option<&str>) -> Result<(Option<String>, Option<u64>), ()> {
    let Some(raw) = raw else {
        return Ok((None, None));
    };
    let mut session = None;
    let mut limit = None;
    for pair in raw.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let key = panel_files_decode(key)?;
        let value = panel_files_decode(value)?;
        match key.as_str() {
            "session" if session.is_none() => session = Some(value),
            "limit" if limit.is_none() => limit = Some(value.parse::<u64>().map_err(|_| ())?),
            _ => return Err(()),
        }
    }
    Ok((session, limit))
}

/// `GET /api/panel/files?path=<relative path>`: the Files pane's read-only directory listing.
///
/// The answer names one workspace root by a literal label — never a path — plus a normalized
/// relative path echoed back. Entries come from [`files::list`]: sorted by name, capped at
/// [`files::MAX_LIST_ENTRIES`] with a typed refusal rather than a truncated prefix, and carrying
/// only a name, a kind and a length. File bytes, symlink targets, non-UTF-8 names and every host
/// path stay out of the wire format.
///
/// Loopback and this boot's panel token, like the other panel reads. A query this API cannot parse
/// is its own 400 with the panel's error shape, not the extractor's plain-text rejection.
async fn panel_files_api(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    RawQuery(raw): RawQuery,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let binding = page_api_binding(&method, &uri);
    if !app.panel_authorized_or_principal(&headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }

    // The only parameter is `path`; an unknown one (the MCP capability's `root`, say) is refused
    // rather than ignored, so no request can even look like it selects another root. The query is
    // decoded strictly: a percent-encoding that is not UTF-8 is a bad request, not a lossy name.
    let path = match panel_files_query(raw.as_deref()) {
        Ok(path) => path,
        Err(()) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "bad_query",
                Some("the request named an unknown or malformed parameter".to_owned()),
            )
        }
    };
    if path.contains('\0') {
        // A NUL cannot name anything on disk; it is a malformed request, not a filesystem refusal.
        return error_response(
            StatusCode::BAD_REQUEST,
            "bad_path",
            Some("the path must stay inside the workspace".to_owned()),
        );
    }

    match files::list(&app.files_root, Path::new(&path)) {
        Ok(entries) => Json(FilesListing {
            root: "workspace",
            path: files_relative_path(Path::new(&path)),
            entries: entries.into_iter().map(FilesEntry::from).collect(),
            truncated: false,
        })
        .into_response(),
        Err(error) => panel_files_refusal(error),
    }
}

/// Parse the Files listing's one parameter from the raw query: `path` once, as strict UTF-8.
///
/// A missing parameter is the root. Anything else — another parameter name (the MCP capability's
/// `root` selector, for one), a duplicate `path`, a malformed `%` escape or a percent-encoded byte
/// sequence that is not UTF-8 — is a bad request, never a silently lossy name.
fn panel_files_query(raw: Option<&str>) -> Result<String, ()> {
    let Some(raw) = raw else {
        return Ok(String::new());
    };
    let mut path = None;
    for pair in raw.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if panel_files_decode(key)? != "path" || path.is_some() {
            return Err(());
        }
        path = Some(panel_files_decode(value)?);
    }
    Ok(path.unwrap_or_default())
}

/// Percent-decode one query component as strict UTF-8, with `+` read as a space (form encoding).
fn panel_files_decode(component: &str) -> Result<String, ()> {
    let bytes = component.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => decoded.push(b' '),
            b'%' => {
                let high = *bytes.get(index + 1).ok_or(())?;
                let low = *bytes.get(index + 2).ok_or(())?;
                decoded.push((files_hex(high).ok_or(())? << 4) | files_hex(low).ok_or(())?);
                index += 3;
                continue;
            }
            byte => decoded.push(byte),
        }
        index += 1;
    }
    String::from_utf8(decoded).map_err(|_| ())
}

fn files_hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// The wire document: one bounded page of one directory.
#[derive(Serialize)]
struct FilesListing {
    /// Always the literal `workspace`: the panel's V1 listing offers one root and no other.
    root: &'static str,
    /// The normalized relative path the listing is of; `""` is the root itself.
    path: String,
    entries: Vec<FilesEntry>,
    /// Always `false` today. A directory over the cap is refused, never cut; the field is here so a
    /// later page window can report a cut without changing the document's shape.
    truncated: bool,
}

/// One directory entry, as the panel renders it: no bytes, no path, no link target.
#[derive(Serialize)]
struct FilesEntry {
    name: String,
    kind: &'static str,
    len: u64,
}

impl From<files::Entry> for FilesEntry {
    fn from(entry: files::Entry) -> Self {
        Self {
            name: entry.name,
            kind: files_kind(entry.kind),
            len: entry.len,
        }
    }
}

fn files_kind(kind: files::Kind) -> &'static str {
    match kind {
        files::Kind::File => "file",
        files::Kind::Directory => "directory",
        files::Kind::Other => "other",
    }
}

/// The echo path, normalized: only normal components survive [`files::list`]'s validation, and the
/// separators are `/` on every host so the panel reads one spelling.
fn files_relative_path(path: &Path) -> String {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(part) => part.to_str(),
            // Validation already refused `..` and absolute paths; a `.` is not echoed.
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Map the capability's typed refusal to the panel's error shape. The capability's own sentence is
/// never echoed: it can tell what the filesystem said, while this API's vocabulary is fixed.
fn panel_files_refusal(error: files::FilesError) -> Response {
    use files::FilesError;

    let (status, code, sentence) = match error {
        FilesError::Absolute
        | FilesError::Parent
        | FilesError::OutsideRoot
        | FilesError::AlternateSpelling => (
            StatusCode::BAD_REQUEST,
            "bad_path",
            "the path must stay inside the workspace",
        ),
        FilesError::NonUtf8Name => (
            StatusCode::BAD_REQUEST,
            "invalid_name",
            "a name in the directory cannot be listed",
        ),
        FilesError::NotFound => (
            StatusCode::NOT_FOUND,
            "not_found",
            "the workspace has no such directory",
        ),
        FilesError::NotADirectory => (
            StatusCode::BAD_REQUEST,
            "not_a_directory",
            "the path is not a directory",
        ),
        FilesError::TooManyEntries { .. } => (
            StatusCode::BAD_REQUEST,
            "too_many_entries",
            "the directory has too many entries to list",
        ),
        // A listing reads no file and creates nothing; if one of these ever surfaced it would be a
        // bug. An internal error says so without putting a filesystem detail on the wire.
        FilesError::NotText
        | FilesError::NotAFile
        | FilesError::MissingParent
        | FilesError::NoName
        | FilesError::AlreadyExists
        | FilesError::TooLarge { .. }
        | FilesError::Io(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "files_unavailable",
            "the workspace could not be read",
        ),
    };
    error_response(status, code, Some(sentence.to_owned()))
}

/// The largest first-bytes window the panel preview will read. A longer file is shown truncated,
/// never refused: the caller sees `truncated: true` and knows it is not looking at the whole file.
pub(crate) const PREVIEW_MAX_BYTES: usize = 64 * 1024;

/// `GET /api/panel/files/preview?path=<relative file>`: a bounded UTF-8 view of one workspace file.
///
/// The answer names the workspace by the literal `workspace` label, never a host path. It carries
/// the normalized relative path, the `utf8` encoding, the byte count, an honest truncation flag and
/// the first-bytes text. No write field and no second byte field exist on this wire shape.
///
/// The gate and query are the listing's: loopback peer, this boot's token, and `path` as the only
/// parameter. A `root` selector is refused rather than ignored, so no request can even look like it
/// picks a second root. A malformed query is this API's own 400, not the extractor's plain text.
async fn panel_files_preview_api(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    RawQuery(raw): RawQuery,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let binding = page_api_binding(&method, &uri);
    if !app.panel_authorized_or_principal(&headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }

    let path = match panel_files_query(raw.as_deref()) {
        Ok(path) => path,
        Err(()) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "bad_query",
                Some("the request named an unknown or malformed parameter".to_owned()),
            )
        }
    };
    if path.contains('\0') {
        return error_response(
            StatusCode::BAD_REQUEST,
            "bad_path",
            Some("the path must stay inside the workspace".to_owned()),
        );
    }

    match files::read_preview(&app.files_root, Path::new(&path), PREVIEW_MAX_BYTES) {
        Ok(preview) => Json(FilePreview {
            root: "workspace",
            path: files_relative_path(Path::new(&path)),
            encoding: "utf8",
            bytes: preview.bytes,
            truncated: preview.truncated,
            text: preview.text,
        })
        .into_response(),
        Err(error) => panel_files_preview_refusal(error),
    }
}

/// The preview's wire document: one bounded window of one file, never bytes for writing back.
#[derive(Serialize)]
struct FilePreview {
    /// Always the literal `workspace`: the panel's V1 preview offers one root and no other.
    root: &'static str,
    /// The normalized relative path that was previewed; separators are `/` on every host.
    path: String,
    /// Always `utf8`; a file that is not text is refused, not decoded lossily or as base64.
    encoding: &'static str,
    bytes: usize,
    truncated: bool,
    text: String,
}

/// Map the preview's typed refusals to this API's fixed vocabulary. The capability's own sentence
/// can name what the filesystem said, so it never reaches the wire; every refusal is a fixed word
/// and sentence with no host path, byte dump or symlink target.
fn panel_files_preview_refusal(error: files::FilesError) -> Response {
    use files::FilesError;

    let (status, code, sentence) = match error {
        FilesError::Absolute
        | FilesError::Parent
        | FilesError::NonUtf8Name
        | FilesError::AlternateSpelling
        | FilesError::NotAFile => (
            StatusCode::BAD_REQUEST,
            "bad_path",
            "the path must stay inside the workspace",
        ),
        FilesError::OutsideRoot => (
            StatusCode::BAD_REQUEST,
            "outside_workspace",
            "the path resolves outside the workspace",
        ),
        FilesError::NotText => (
            StatusCode::BAD_REQUEST,
            "not_text",
            "the file is not UTF-8 text",
        ),
        FilesError::TooLarge { .. } => (
            StatusCode::BAD_REQUEST,
            "too_large",
            "the file is too large to preview",
        ),
        FilesError::NotFound => (
            StatusCode::NOT_FOUND,
            "not_found",
            "the workspace has no such file",
        ),
        // A preview opens one file and creates nothing; if one of these surfaced it would be a bug.
        // An internal error says so without putting a filesystem detail on the wire.
        FilesError::MissingParent
        | FilesError::NoName
        | FilesError::AlreadyExists
        | FilesError::NotADirectory
        | FilesError::TooManyEntries { .. }
        | FilesError::Io(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "files_unavailable",
            "the workspace could not be read",
        ),
    };
    error_response(status, code, Some(sentence.to_owned()))
}

/// At most this many rendered lines in a diff view. `truncated` says when either this budget or a
/// 64 KiB side cut the answer; the query never lets a caller raise the cap.
const DIFF_MAX_LINES: usize = 200;

/// The longest accepted session id. Real work ids are short; the literal `machine` names an
/// unattributed write. A bounded, printable id cannot become a path or a second query selector.
const DIFF_SESSION_MAX_BYTES: usize = 128;

/// Parse the diff's two parameters from the raw query, strictly. This reuses the listing's decoder,
/// so a bad `%` escape or a non-UTF-8 byte is refused the same way; a `path` key is handled exactly
/// as the preview handles it. `session` is mandatory, and any other key — notably the MCP
/// capability's `root` selector — or a duplicate key is refused rather than ignored.
fn panel_files_diff_query(raw: Option<&str>) -> Result<(String, String), ()> {
    let raw = raw.ok_or(())?;
    let mut path = None;
    let mut session = None;
    for pair in raw.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        match panel_files_decode(key)? {
            key if key == "path" => {
                if path.is_some() {
                    return Err(());
                }
                path = Some(panel_files_decode(value)?);
            }
            key if key == "session" => {
                if session.is_some() {
                    return Err(());
                }
                session = Some(panel_files_decode(value)?);
            }
            _ => return Err(()),
        }
    }
    Ok((path.unwrap_or_default(), session.ok_or(())?))
}

/// Whether a session selector is the literal `machine` or a bounded printable id. The characters
/// are deliberately a small grammar: it is an attribution key, never a path or a free-form string
/// that could be reflected into an error sentence.
fn valid_diff_session(session: &str) -> bool {
    if session == "machine" {
        return true;
    }
    !session.is_empty()
        && session.len() <= DIFF_SESSION_MAX_BYTES
        && session
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

/// `GET /api/panel/files/diff?path=<relative file>&session=<id|machine>`: the bounded before/after
/// view of one workspace file, attributed to the work session that made the write.
///
/// The answer carries the normalized relative path and the session it was asked for, never a host
/// path or a captured byte in an error. A session other than the one that captured the baseline is
/// indistinguishable from a missing baseline: 404 `no_baseline` with zero diff bytes. Every other
/// refusal is the preview's fixed vocabulary with a next-action sentence and no `lines` field.
async fn panel_files_diff_api(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    RawQuery(raw): RawQuery,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let binding = page_api_binding(&method, &uri);
    if !app.panel_authorized_or_principal(&headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }

    let (path, session) = match panel_files_diff_query(raw.as_deref()) {
        Ok(parsed) => parsed,
        Err(()) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "bad_query",
                Some(
                    "send only path and one bounded printable session parameter and retry"
                        .to_owned(),
                ),
            )
        }
    };
    if path.contains('\0') {
        return error_response(
            StatusCode::BAD_REQUEST,
            "bad_path",
            Some("use a relative path inside the workspace and retry".to_owned()),
        );
    }
    if !valid_diff_session(&session) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "bad_query",
            Some("the session must be a short printable id or the literal machine".to_owned()),
        );
    }

    // The lookup key is the decoded relative path — the same string the write seam captured —
    // paired with the requested session. A different session cannot name another session's bytes.
    let Some(baseline) = app.baselines.get(&session, &path) else {
        return error_response(
            StatusCode::NOT_FOUND,
            "no_baseline",
            Some(
                "there is no baseline for this session in this boot; write the file in this session and retry"
                    .to_owned(),
            ),
        );
    };

    // The after side uses the same bounded, containment-checked read the MCP capability uses.
    // `read` refuses an over-cap file, so take the preview's bounded window in that case and carry
    // its honest truncation flag forward; without it a large current file with few changed lines
    // would be presented as a complete, unqualified diff (review A1).
    let (after, after_truncated) =
        match files::read(&app.files_root, Path::new(&path), PREVIEW_MAX_BYTES) {
            Ok(bytes) => (bytes, false),
            Err(files::FilesError::TooLarge { .. }) => {
                match files::read_preview(&app.files_root, Path::new(&path), PREVIEW_MAX_BYTES) {
                    Ok(preview) => (preview.text.into_bytes(), true),
                    Err(error) => return panel_files_diff_refusal(error),
                }
            }
            Err(error) => return panel_files_diff_refusal(error),
        };

    // An `existed: false` baseline is a first write: give the engine `None` so the view says
    // `new_file` with all-Added lines, not an existing-empty-file modification (review A2).
    let before = baseline.existed.then_some(&baseline);
    let diff = match diff_text(before, &after, DIFF_MAX_LINES) {
        Ok(diff) => diff,
        Err(DiffError::NotText) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "not_text",
                Some(
                    "the baseline or current file is not UTF-8 text; use a text file and retry"
                        .to_owned(),
                ),
            )
        }
    };

    Json(project_diff(
        files_relative_path(Path::new(&path)),
        session,
        true,
        diff,
        after_truncated,
    ))
    .into_response()
}

/// Map the after-side read's typed refusals to the same fixed vocabulary as the preview. The
/// capability's own sentence is never echoed: every one of these is a fixed word and a next-action
/// sentence with no host path, line text or raw byte.
fn panel_files_diff_refusal(error: files::FilesError) -> Response {
    use files::FilesError;

    let (status, code, sentence) = match error {
        FilesError::Absolute
        | FilesError::Parent
        | FilesError::NonUtf8Name
        | FilesError::AlternateSpelling
        | FilesError::NotAFile => (
            StatusCode::BAD_REQUEST,
            "bad_path",
            "use a relative path inside the workspace and retry",
        ),
        FilesError::OutsideRoot => (
            StatusCode::BAD_REQUEST,
            "outside_workspace",
            "use a path inside the workspace and retry",
        ),
        FilesError::NotText => (
            StatusCode::BAD_REQUEST,
            "not_text",
            "the baseline or current file is not UTF-8 text; use a text file and retry",
        ),
        FilesError::TooLarge { .. } => (
            StatusCode::BAD_REQUEST,
            "too_large",
            "the file is too large to read; use a smaller file and retry",
        ),
        FilesError::NotFound => (
            StatusCode::NOT_FOUND,
            "not_found",
            "the workspace has no such file; check the path and retry",
        ),
        FilesError::MissingParent
        | FilesError::NoName
        | FilesError::AlreadyExists
        | FilesError::NotADirectory
        | FilesError::TooManyEntries { .. }
        | FilesError::Io(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "files_unavailable",
            "the workspace could not be read; retry later",
        ),
    };
    error_response(status, code, Some(sentence.to_owned()))
}

/// The transcript's facts: the panel's bounded audit tail, read once per request, plus this boot's
/// token and id and the instant a running call's duration is measured to.
fn activity_facts(
    app: &AppState,
    _selected_txn: Option<&str>,
    _selected_session: Option<&str>,
) -> activity::ActivityFacts {
    let (audit, truncated) =
        match read_audit_tail(&app.data.join("events.jsonl"), panel::TIMELINE_LINES) {
            Ok(tail) => (Some(tail.lines), tail.truncated),
            // The transcript says the audit could not be read; that is not the empty record.
            Err(_) => (None, false),
        };
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0);

    #[cfg(test)]
    let txns = txn_facts(app, audit.as_deref(), now_ms);
    #[cfg(test)]
    let sessions = session_facts(app, audit.as_deref(), &txns);

    activity::ActivityFacts {
        #[cfg(test)]
        txns,
        #[cfg(test)]
        sessions,
        #[cfg(test)]
        selected_txn: _selected_txn.map(str::to_owned),
        #[cfg(test)]
        selected_session: _selected_session.map(str::to_owned),
        #[cfg(test)]
        host: crate::console::host_name().unwrap_or_else(|| "this machine".to_owned()),
        #[cfg(test)]
        version: app.release.version.clone(),
        #[cfg(test)]
        channel: app.release.channel.clone(),
        audit,
        truncated,
        now_ms,
        boot: app.boot,
        #[cfg(test)]
        panel_token: app.panel_token.clone(),
    }
}

/// The live sessions as the pages show them: the registry's holder and goal, the working
/// transaction, and the newest call the bounded record carries for that session.
fn session_facts(
    app: &AppState,
    audit: Option<&[serde_json::Value]>,
    txns: &[panel::TxnFact],
) -> Vec<panel::SessionFacts> {
    app.terminal
        .list()
        .into_iter()
        .map(|session| {
            let id = session.id.as_str();
            let open = app
                .txns
                .working_on(&SessionRef::new(id))
                .and_then(|id| app.txns.get(&id));
            let last = audit.and_then(|lines| {
                lines.iter().rev().find_map(|line| {
                    let tool = line.get("tool").and_then(serde_json::Value::as_str)?;
                    if crate::panel_workspace::session_for_row(line, txns).as_deref() != Some(id) {
                        return None;
                    }
                    let at_ms = line
                        .get("ts_ms")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(0);
                    Some((tool.to_owned(), at_ms))
                })
            });
            panel::SessionFacts {
                kind: session.kind.as_str().to_owned(),
                shell: session.shell,
                id: id.to_owned(),
                holder: panel::holder_label(&session.holder),
                goal: session.goal.as_ref().map(|goal| goal.text().to_owned()),
                goal_by: session
                    .goal
                    .as_ref()
                    .map(|goal| panel::holder_label(goal.by())),
                open_txn: open.as_ref().map(|txn| txn.id().as_str().to_owned()),
                open_purpose: open.as_ref().map(|txn| txn.purpose().to_owned()),
                last_call: last.as_ref().map(|(tool, _)| tool.clone()),
                last_call_at_ms: last.as_ref().map(|(_, at_ms)| *at_ms),
                alive: session.alive,
            }
        })
        .collect()
}

/// The door a row names, as a person reads it: the author of a claim the tail still carries.
fn row_author(line: &serde_json::Value) -> String {
    let transport = line
        .get("transport")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let token = line.get("token_id").and_then(serde_json::Value::as_str);
    match transport {
        "loopback" => "the install door".to_owned(),
        "panel" => "the panel".to_owned(),
        "console" => match token {
            Some("operator") => "the console operator".to_owned(),
            Some(id) => format!("token {id}"),
            None => "the console".to_owned(),
        },
        "mesh" => "a mesh peer".to_owned(),
        _ => "not recorded".to_owned(),
    }
}

/// Every working transaction and every transaction the audit names, with the receipt this process
/// still holds. Working ids are seeded from the registry so a rotated-out `txn.begin` cannot hide a
/// recovery target.
///
/// A transaction's group is its row's `txn` field. When the registry has the record, its counters
/// are the device's totals and `retained` is true. When it does not (a restart, or eviction past the
/// retention window), the group survives from the audit with `retained: false`: its counters and its
/// declared ending lived in the receipt and are not invented, but the claim the transaction's own
/// `txn.begin` row still carries in this tail — the purpose and the door — is reported. When that
/// begin row is outside the bounded tail, the purpose falls back to "(purpose not retained)".
fn txn_facts(
    app: &AppState,
    audit: Option<&[serde_json::Value]>,
    now_ms: u64,
) -> Vec<panel::TxnFact> {
    use std::collections::HashMap;

    let lines = audit.unwrap_or(&[]);
    let mut ids: Vec<String> = Vec::new();
    // The live registry is authoritative for working records. Their declaration row may have
    // rotated out of the bounded audit tail, but the operator must still be able to see and end them.
    for txn in app.txns.working() {
        let id = txn.id().as_str().to_owned();
        if !ids.iter().any(|seen| seen == &id) {
            ids.push(id);
        }
    }
    // The declaration's own row, by the call id its ending shares: the purpose and the author of a
    // registry-less transaction are still in the tail when that row is.
    let mut claim_by_call: HashMap<u64, (String, String)> = HashMap::new();
    for line in lines {
        if let Some(txn) = line
            .get("txn")
            .and_then(serde_json::Value::as_str)
            .filter(|txn| !txn.is_empty())
        {
            if !ids.iter().any(|seen| seen == txn) {
                ids.push(txn.to_owned());
            }
        }
        let is_begin = line.get("event").and_then(serde_json::Value::as_str) == Some("begin");
        let is_txn_begin =
            line.get("tool").and_then(serde_json::Value::as_str) == Some("txn.begin");
        if is_begin && is_txn_begin {
            if let (Some(call), Some(purpose)) = (
                line.get("id").and_then(serde_json::Value::as_u64),
                line.get("args")
                    .and_then(serde_json::Value::as_str)
                    .and_then(|args| args.strip_prefix("purpose="))
                    .filter(|purpose| !purpose.is_empty()),
            ) {
                claim_by_call.insert(call, (purpose.to_owned(), row_author(line)));
            }
        }
    }

    let mut facts: Vec<panel::TxnFact> = Vec::with_capacity(ids.len());
    for id in &ids {
        if let Some(txn) = app.txns.get(&TxnId::new(id)) {
            let started = txn.started_at_ms().max(0) as u64;
            let ended = txn.ended_at_ms().map(|ended| ended.max(0) as u64);
            let duration = ended
                .map(|ended| ended.saturating_sub(started))
                .unwrap_or_else(|| now_ms.saturating_sub(started));
            facts.push(panel::TxnFact {
                id: id.clone(),
                purpose: txn.purpose().to_owned(),
                author: panel::holder_label(txn.by()),
                session: txn.session().map(|session| session.as_str().to_owned()),
                work_session: txn.work_session().map(|work| work.as_str().to_owned()),
                state: crate::txns::state_name(txn.state()).to_owned(),
                reason: txn.reason().map(str::to_owned),
                started_at_ms: started,
                ended_at_ms: ended,
                calls: txn.calls(),
                failures: txn.failures(),
                refusals: txn.refusals(),
                duration_ms: duration,
                retained: true,
            });
            continue;
        }

        // The audit keeps the work and the claim its declaration row wrote; the receipt, its counts
        // and its ending are this process's, and they died with it. A declaration whose begin row is
        // outside the bounded tail leaves the claim unretained too.
        let mut started: Option<u64> = None;
        let mut claim: Option<(String, String)> = None;
        for line in lines
            .iter()
            .filter(|line| line.get("txn").and_then(serde_json::Value::as_str) == Some(id.as_str()))
        {
            if let Some(at) = line.get("ts_ms").and_then(serde_json::Value::as_u64) {
                started = Some(started.map_or(at, |seen| seen.min(at)));
            }
            if claim.is_none() {
                claim = line
                    .get("id")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|call| claim_by_call.get(&call))
                    .cloned();
            }
        }
        let Some(started) = started else {
            continue;
        };
        let (purpose, author) = claim.unwrap_or_default();
        facts.push(panel::TxnFact {
            id: id.clone(),
            purpose,
            author,
            session: None,
            // The receipt is gone; no work id is invented for an audit-only group.
            work_session: None,
            state: "unknown".to_owned(),
            reason: None,
            started_at_ms: started,
            ended_at_ms: None,
            calls: 0,
            failures: 0,
            refusals: 0,
            duration_ms: 0,
            retained: false,
        });
    }

    // Stable newest-first, so the ledger and the timeline cannot disagree about order.
    facts.sort_by_key(|fact| std::cmp::Reverse(fact.started_at_ms));
    facts
}

/// The newest `limit` lines of the audit file, and whether older lines exist beyond them.
struct AuditTail {
    lines: Vec<serde_json::Value>,
    truncated: bool,
}

/// Read the audit from the end: the panel shows 200 lines, so a forward read of a 64 MiB file would
/// parse hundreds of thousands of lines and then throw them away.
///
/// A byte window starts at the end and grows until it holds more than `limit` complete nonblank
/// lines (or reaches the start of the file); only then are the last `limit` lines parsed. A window
/// starting within the file omits its first possible fragment. The extra complete line proves a cut.
/// Sparse or blank logs can require reading the full metadata length; this is not a fixed byte cap.
fn read_audit_tail(path: &Path, limit: usize) -> io::Result<AuditTail> {
    use std::fs::File;
    use std::io::{Read, Seek, SeekFrom};

    /// One read that holds several hundred short audit lines; the window doubles for longer lines.
    const WINDOW: u64 = 64 * 1024;

    let mut file = match File::open(path) {
        Ok(file) => file,
        // A device that has never audited anything has no file; that is an empty record, not an
        // unreadable one.
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(AuditTail {
                lines: Vec::new(),
                truncated: false,
            })
        }
        Err(error) => return Err(error),
    };
    let length = file.metadata()?.len();
    let mut window = WINDOW;
    let (bytes, start) = loop {
        let start = length.saturating_sub(window);
        let mut bytes = vec![0u8; (length - start) as usize];
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut bytes)?;
        let text = String::from_utf8_lossy(&bytes);
        let complete_nonblank = text
            .lines()
            .skip(usize::from(start != 0))
            .filter(|line| !line.trim().is_empty())
            .count();
        if start == 0 || complete_nonblank > limit {
            break (bytes, start);
        }
        window = window.saturating_mul(2);
    };

    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<&str> = text
        .lines()
        .skip(usize::from(start != 0))
        .filter(|line| !line.trim().is_empty())
        .collect();
    // At nonzero start the loop found an extra complete entry; at byte zero this is the full count.
    let truncated = lines.len() > limit;
    if lines.len() > limit {
        lines.drain(..lines.len() - limit);
    }
    let lines = lines
        .into_iter()
        .map(|line| {
            // The same fallback `Store::tail_events` uses: a corrupt line is shown as text rather
            // than taking the whole record with it. The Timeline ignores it; it has no tool.
            serde_json::from_str(line)
                .unwrap_or_else(|_| serde_json::Value::String(line.to_owned()))
        })
        .collect();

    Ok(AuditTail { lines, truncated })
}

/// Read every fact the rendered panel shows, from the same sources `/api/panel` reads. One read
/// per request: a browser reload is a fresh look at the machine, and nothing is cached in between.
fn panel_facts(app: &AppState) -> panel::PanelFacts {
    let state = app
        .store
        .load()
        .ok()
        .and_then(|state| serde_json::to_value(state).ok());
    // One bounded read of the device's own audit feeds both the Timeline and the older "Recent
    // events" table. The table shows the last ten of those lines, exactly the tail it showed before;
    // a failed read is still the empty table, while the Timeline says the audit could not be read.
    let (events, audit, audit_truncated) =
        match read_audit_tail(&app.data.join("events.jsonl"), panel::TIMELINE_LINES) {
            Ok(tail) => {
                let start = tail.lines.len().saturating_sub(EVENT_TAIL);
                let events = tail.lines[start..].to_vec();
                (events, Some(tail.lines), tail.truncated)
            }
            Err(_) => (Vec::new(), None, false),
        };
    let data_dir = app.data.display().to_string();
    let (token_file, token_command) = panel::token_facts(&data_dir);
    let console_url = std::fs::read_to_string(app.data.join("console.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|value| {
            value
                .get("url")
                .and_then(serde_json::Value::as_str)
                .filter(|url| !url.is_empty())
                .map(str::to_owned)
        });
    let rendered_at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0);

    let txns = txn_facts(app, audit.as_deref(), rendered_at_ms);
    let sessions = session_facts(app, audit.as_deref(), &txns);
    panel::PanelFacts {
        version: app.release.version.clone(),
        channel: app.release.channel.clone(),
        sha256: app.release.sha256.clone(),
        pid: std::process::id(),
        data_dir,
        mcp_endpoint: format!("http://127.0.0.1:{}/mcp", app.port),
        token_file,
        token_command,
        state,
        events,
        audit,
        audit_truncated,
        console_attempt: crate::console::last_attempt(),
        console_url,
        sessions,
        txns,
        panel_token: app.panel_token.clone(),
    }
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

/// `GET /api/runs/:id`: one run's record, for the transcript's click-to-expand.
///
/// Loopback and this boot's panel token: the record carries the full command line, which is more
/// than the journal's capped summary, so it must not be readable by a page that lacks the token.
async fn panel_run(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let binding = page_api_binding(&method, &uri);
    if !app.panel_authorized_or_principal(&headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }
    let runs = crate::capabilities::runs::Runs::new(&app.data, &app.data.join("workspace"));
    match runs.get(&id) {
        Ok(record) => Json(serde_json::json!({ "ok": true, "run": record })).into_response(),
        Err(crate::capabilities::runs::RunsError::UnknownRun) => {
            error_response(StatusCode::NOT_FOUND, "unknown_run", None)
        }
        Err(_) => error_response(StatusCode::INTERNAL_SERVER_ERROR, "run_unreadable", None),
    }
}

/// `GET /api/panel/txns`: every working transaction, including one whose `txn.begin` row has
/// rotated out of the bounded audit tail. Loopback and this boot's panel token, because purposes,
/// sessions and authors are operator details; public health carries only the used/max counts.
async fn panel_txns(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    if !app.panel_authorized(&headers) {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0);
    Json(serde_json::json!({
        "txns_working": app.txns.working_count(),
        "txns_max": MAX_OPEN_TXNS,
        "txns": txn_facts(&app, None, now_ms),
    }))
    .into_response()
}

/// `POST /api/panel/session/:id/end`: commit the Session's working record, leaving Terminal and
/// Browser resources alive. The authorization audit row is durable before the registry changes.
async fn panel_session_end(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Response {
    let binding = page_api_binding(&method, &uri);
    if !peer.ip().is_loopback() || !app.panel_authorized_or_principal(&headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    if !panel_session_known(&app, &id) {
        return error_response(StatusCode::NOT_FOUND, "unknown_session", None);
    }
    // A `work-` id resolves through the recorded work session; every other id keeps the terminal
    // session path. Neither falls back to a different record.
    let txn_id = match work_session_id(&id) {
        Some(work) => app.txns.working_on_work(&work),
        None => app.txns.working_on(&SessionRef::new(id.as_str())),
    };
    let Some(txn_id) = txn_id else {
        return error_response(StatusCode::CONFLICT, "no_working_session", None);
    };
    let Some(txn) = app.txns.get(&txn_id) else {
        return error_response(StatusCode::CONFLICT, "no_working_session", None);
    };
    let goal_now = crate::txns::goal_now(&app.terminal, &txn);
    let at_ms = now_ms();
    let audit_id = app.audit.next_id();
    let args = format!("purpose={}", txn.purpose());
    if !app
        .audit
        .begin(
            audit_id,
            at_ms,
            "txn.commit",
            "allow",
            crate::mcp::Arrival::Panel,
            None,
            None,
            Some(&args),
            Some(txn_id.as_str()),
            false,
        )
        .await
    {
        return panel_not_audited();
    }
    match app.txns.end(
        &txn_id,
        &Holder::panel(),
        TxnState::Committed,
        None,
        goal_now,
        at_ms,
    ) {
        Ok(receipt) => {
            app.audit
                .end(
                    audit_id,
                    at_ms,
                    true,
                    None,
                    crate::mcp::Arrival::Panel,
                    None,
                    None,
                    Some("committed"),
                    None,
                    Some(txn_id.as_str()),
                )
                .await;
            Json(receipt.to_json()).into_response()
        }
        Err(_) => {
            app.audit
                .end(
                    audit_id,
                    at_ms,
                    false,
                    Some("no_working_session"),
                    crate::mcp::Arrival::Panel,
                    None,
                    None,
                    None,
                    None,
                    Some(txn_id.as_str()),
                )
                .await;
            error_response(StatusCode::CONFLICT, "no_working_session", None)
        }
    }
}

/// The `name=value` fields of a panel form body, in order. Values are not percent-decoded: these
/// forms send a hex token and fixed words, so decoding could only change a value the endpoint
/// would refuse.
fn form_fields(body: &[u8]) -> Vec<(&str, &str)> {
    std::str::from_utf8(body)
        .unwrap_or_default()
        .split('&')
        .filter_map(|field| field.split_once('='))
        .collect()
}

/// The answer page of an abort that changed nothing: the reason, what to do next, and the way back.
fn abort_error_page(status: StatusCode, heading: &str, message: &str, next: &str) -> Response {
    (
        status,
        Html(
            panel::action_page(
                "Summrise — abort transaction",
                heading,
                message,
                Some(next),
                &[],
                None,
                &[
                    ("/activity", "Back to Activity"),
                    ("/panel", "Open the panel"),
                ],
            )
            .into_string(),
        ),
    )
        .into_response()
}

/// `POST /api/panel/txns/:id/abort`: an explicit Owner recovery action.
///
/// It is a panel form action, so it answers pages, never JSON: the first press asks for
/// confirmation and only the form's explicit yes ends the record. The authorization audit row is
/// durable before the registry changes; if it cannot be written, the working record is untouched.
async fn panel_txn_abort(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    axum::extract::Path(id): axum::extract::Path<String>,
    body: Bytes,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let fields = form_fields(&body);
    let form_value = serde_json::Value::Object(
        fields
            .iter()
            .map(|(name, value)| ((*name).to_owned(), serde_json::json!(*value)))
            .collect(),
    );
    // One reading of the form for both the action and the principal binding: a duplicated
    // field collapses to the same value in both (the last one), so a proof cannot be signed
    // over one value while the action uses another.
    let form_token = form_value
        .get("panel_token")
        .and_then(serde_json::Value::as_str);
    let confirmed = form_value
        .get("confirm")
        .and_then(serde_json::Value::as_str)
        == Some("yes");
    let binding = page_api_binding_body(&method, &uri, Some(&form_value));
    let authorized = app.panel_authorized(&headers)
        || form_token.is_some_and(|presented| app.panel_token_matches(presented))
        || app.panel_principal_admitted(&headers, &binding);
    if !authorized {
        return abort_error_page(
            StatusCode::FORBIDDEN,
            "This panel is not authorized",
            "The request did not carry this boot's panel token.",
            "Reload the panel: a device restart rotates the token and the open page becomes stale.",
        );
    }
    // The token the confirmation form must carry: whichever one authorized this request.
    let presented = form_token.map(str::to_owned).unwrap_or_else(|| {
        headers
            .get(PANEL_TOKEN_HEADER)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned()
    });

    let id = TxnId::new(id);
    let Some(txn) = app.txns.get(&id) else {
        return abort_error_page(
            StatusCode::NOT_FOUND,
            "That transaction is not here",
            "No transaction with this id is recorded on this machine.",
            "Reload Activity to see the current record.",
        );
    };
    if !txn.is_working() {
        return abort_error_page(
            StatusCode::CONFLICT,
            "That transaction already ended",
            "It is no longer working, so there is nothing to abort.",
            "Reload Activity to see the current record.",
        );
    }
    if !confirmed {
        let purpose = txn.purpose().to_owned();
        return Html(
            panel::action_page(
                "Summrise — abort transaction",
                "Abort this transaction?",
                "This ends the working record. It does not undo work already done.",
                Some("Aborting is a declaration about the record, not an atomic rollback."),
                &[
                    ("Transaction", id.as_str().to_owned()),
                    ("Purpose", purpose),
                    ("State", "working".to_owned()),
                ],
                Some(panel::abort_confirm_form(id.as_str(), &presented)),
                &[
                    ("/activity", "Keep it running"),
                    ("/panel", "Open the panel"),
                ],
            )
            .into_string(),
        )
        .into_response();
    }
    let goal_now = crate::txns::goal_now(&app.terminal, &txn);
    let at_ms = now_ms();
    let audit_id = app.audit.next_id();
    if !app
        .audit
        .begin(
            audit_id,
            at_ms,
            "txn.abort",
            "allow",
            crate::mcp::Arrival::Panel,
            None,
            None,
            Some(PANEL_TXN_ABORT_REASON),
            Some(id.as_str()),
            false,
        )
        .await
    {
        return abort_error_page(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The abort was not recorded",
            "The device's event log could not be written, so nothing was ended.",
            "No change was made. Reload Activity and try again.",
        );
    }

    match app.txns.end(
        &id,
        &Holder::panel(),
        TxnState::Aborted,
        Some(PANEL_TXN_ABORT_REASON),
        goal_now,
        at_ms,
    ) {
        Ok(receipt) => {
            app.audit
                .end(
                    audit_id,
                    at_ms,
                    true,
                    None,
                    crate::mcp::Arrival::Panel,
                    None,
                    None,
                    Some("aborted"),
                    None,
                    Some(id.as_str()),
                )
                .await;
            let receipt = receipt.to_json();
            let observed = &receipt["observed"];
            Html(
                panel::action_page(
                    "Summrise — transaction aborted",
                    "Transaction aborted",
                    "The working record was ended from this machine's panel. Work already done is not undone.",
                    None,
                    &[
                        (
                            "Transaction",
                            receipt["txn"].as_str().unwrap_or_default().to_owned(),
                        ),
                        ("Outcome", "aborted".to_owned()),
                        (
                            "Reason",
                            receipt["reason"]
                                .as_str()
                                .unwrap_or(PANEL_TXN_ABORT_REASON)
                                .to_owned(),
                        ),
                        (
                            "Observed",
                            format!(
                                "{} calls · {} failures · {} refusals",
                                observed["calls"], observed["failures"], observed["refusals"]
                            ),
                        ),
                    ],
                    None,
                    &[("/activity", "Back to Activity"), ("/panel", "Open the panel")],
                )
                .into_string(),
            )
            .into_response()
        }
        Err(error) => {
            let (status, code, heading, message, next) = match error {
                TxnError::Unknown => (
                    StatusCode::NOT_FOUND,
                    "unknown_txn",
                    "That transaction is not here",
                    "No transaction with this id is recorded on this machine.",
                    "Reload Activity to see the current record.",
                ),
                TxnError::Ended => (
                    StatusCode::CONFLICT,
                    "txn_ended",
                    "That transaction already ended",
                    "It is no longer working, so there is nothing to abort.",
                    "Reload Activity to see the current record.",
                ),
                _ => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "txn_abort_failed",
                    "The abort did not complete",
                    "The device could not end the record.",
                    "The record may still be working. Reload Activity and try again.",
                ),
            };
            app.audit
                .end(
                    audit_id,
                    at_ms,
                    false,
                    Some(code),
                    crate::mcp::Arrival::Panel,
                    None,
                    None,
                    None,
                    None,
                    Some(id.as_str()),
                )
                .await;
            abort_error_page(status, heading, message, next)
        }
    }
}

/// `GET /api/panel`: what this machine is doing, for a caller standing on it.
///
/// Loopback and this boot's panel token. The shape is deliberately small and read-only: identity, build,
/// how long it has been up, whether the console link is live, and the last few events — the questions
/// `CONTEXT.md` says only the device can answer.
async fn panel_snapshot(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    if !app.panel_authorized(&headers) {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }
    let state = app.store.load().ok();
    // The same tail `state.get` answers, and the same reading of a failure: null says the device
    // could not read its log, which is not the same claim as "nothing was recorded".
    let events = match app.store.tail_events(EVENT_TAIL) {
        Ok(events) => serde_json::json!(events),
        Err(_) => serde_json::Value::Null,
    };
    // The same tail, filtered to the structured update lifecycle: one field added beside `events`
    // so an older panel can ignore it and a reader need not parse free-text verdicts.
    let update_events = match app.store.tail_update_events("update.", EVENT_TAIL) {
        Ok(events) => serde_json::json!(events),
        Err(_) => serde_json::Value::Null,
    };
    // B1: the forward lifecycle tail shares this log and this reader. It is additive: an older
    // panel ignores the field, and `null` means the log could not be read, not "no events".
    let forward_events = match app.store.tail_events_with_prefix("forward.", EVENT_TAIL) {
        Ok(events) => serde_json::json!(events),
        Err(_) => serde_json::Value::Null,
    };
    Json(serde_json::json!({
        "version": app.release.version,
        "channel": app.release.channel,
        "sha256": app.release.sha256,
        "pid": std::process::id(),
        "state": state,
        "data_dir": app.data.display().to_string(),
        "events": events,
        "updateEvents": update_events,
        "forwardEvents": forward_events,
        // The console link's own story. A device cannot report a failure while it is failing, so this
        // is the last attempt it knows about — and it is the one place that knows it: the panel, on the
        // machine, which is where an operator looks when the console says "offline".
        "console_attempt": crate::console::last_attempt(),
    }))
    .into_response()
}

/// The xterm the panel's terminal needs, served from the binary so the page has no CDN dependency.
const PANEL_XTERM_JS: &str = include_str!("../assets/xterm.js");
const PANEL_XTERM_CSS: &str = include_str!("../assets/xterm.css");
const PANEL_XTERM_FIT: &str = include_str!("../assets/addon-fit.js");
/// The panel's own terminal glue, kept apart from the emulator: this is the file that speaks
/// `/api/terminal/*` and knows the page's element ids.
const PANEL_TERMINAL_JS: &str = include_str!("../assets/panel-terminal.js");
/// The workspace's bounded audit poll, Follow behavior and target-aware Browser cast loop.
const PANEL_WORKSPACE_JS: &str = include_str!("../assets/panel-workspace.js");

/// `GET /api/terminal`: the live terminal sessions, read-only, for the panel's list.
async fn panel_terminal(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    if !app.panel_authorized(&headers) {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }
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

#[cfg(test)]
fn test_boot() -> u64 {
    PANEL_TEST_BOOT.with(std::cell::Cell::get)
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
struct PanelCall<'a> {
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

enum PanelCallError {
    SessionMissing(String),
    Txn(summrise_core::TxnError),
    AuditUnwritable,
}

impl PanelCallError {
    fn code(&self) -> &'static str {
        use summrise_core::TxnError;
        match self {
            Self::SessionMissing(_) => "unknown_session",
            Self::AuditUnwritable => "audit_unwritable",
            Self::Txn(error) => match error {
                TxnError::Unknown => "txn_unknown",
                TxnError::Ended => "txn_ended",
                TxnError::NotAuthor => "txn_not_author",
                TxnError::AlreadyOpen => "txn_already_open",
                TxnError::SessionRequired => "session_required",
                TxnError::SessionMismatch => "txn_session_mismatch",
                TxnError::ScopeMismatch => "txn_scope_mismatch",
                TxnError::TooManyOpen => "too_many_txns",
                TxnError::TooManyText => "arguments",
            },
        }
    }

    fn response(self) -> Response {
        let code = self.code();
        match self {
            Self::AuditUnwritable => panel_not_audited(),
            Self::SessionMissing(id) => error_response(
                StatusCode::BAD_REQUEST,
                code,
                Some(terminal::PtyError::UnknownSession { id }.to_string()),
            ),
            Self::Txn(error) => error_response(
                if error == summrise_core::TxnError::TooManyOpen {
                    StatusCode::CONFLICT
                } else {
                    StatusCode::BAD_REQUEST
                },
                code,
                Some(error.to_string()),
            ),
        }
    }
}

/// Reserve the resolved panel participant before audit awaits. A required operation either has a
/// real transaction or a typed refusal; only Bootstrap create may carry no transaction.
async fn panel_call_begin<'a>(
    app: &'a AppState,
    tool: &'static str,
    session: Option<&terminal::SessionId>,
) -> Result<PanelCall<'a>, PanelCallError> {
    let id = app.audit.next_id();
    let mut call = PanelCall {
        id,
        trace: format!("call-{id}"),
        tool,
        txn: None,
        owns_txn: false,
        app,
        reserved: false,
        started: false,
        outcome: None,
    };
    if let Some(session) = session {
        match panel_transaction(app, session) {
            Ok(txn) => {
                call.txn = Some(txn.id);
                call.owns_txn = txn.owned;
                call.reserved = true;
            }
            Err(error) => {
                let error = match error {
                    crate::txns::PanelAdmissionError::SessionMissing => {
                        PanelCallError::SessionMissing(session.as_str().to_owned())
                    }
                    crate::txns::PanelAdmissionError::Txn(error) => PanelCallError::Txn(error),
                };
                // Refusal does not dispatch. Like the MCP denial path, an unwritable denial
                // cannot turn this typed refusal into an allow or a synthetic working record.
                if app
                    .audit
                    .begin(
                        id,
                        now_ms(),
                        tool,
                        "deny",
                        crate::mcp::Arrival::Panel,
                        None,
                        None,
                        Some(error.code()),
                        None,
                        false,
                    )
                    .await
                {
                    app.audit
                        .end(
                            id,
                            now_ms(),
                            false,
                            Some("refused"),
                            crate::mcp::Arrival::Panel,
                            None,
                            None,
                            None,
                            None,
                            None,
                        )
                        .await;
                }
                publish_panel_call(
                    app,
                    "call.denied",
                    &call.trace,
                    serde_json::json!({"tool":tool,"door":"panel","ok":false,"reason":error.code(),"txn":null}),
                );
                return Err(error);
            }
        }
    }
    if !app
        .audit
        .begin(
            id,
            now_ms(),
            tool,
            "allow",
            crate::mcp::Arrival::Panel,
            None,
            None,
            None,
            call.txn.as_ref().map(TxnId::as_str),
            tool == "terminal.create",
        )
        .await
    {
        if let Some(txn) = &call.txn {
            app.txns.touch(txn, now_ms());
            app.txns.record_refusal(txn);
        }
        let _ = call.release(Some("the panel's authorization line could not be written"));
        publish_panel_call(
            app,
            "call.denied",
            &call.trace,
            serde_json::json!({"tool":tool,"door":"panel","ok":false,"reason":"audit_unwritable","txn":call.txn.as_ref().map(TxnId::as_str)}),
        );
        return Err(PanelCallError::AuditUnwritable);
    }
    if let Some(txn) = &call.txn {
        app.txns.touch(txn, now_ms());
        app.txns.record_call(txn);
    }
    call.started = true;
    publish_panel_call(
        app,
        "call.started",
        &call.trace,
        serde_json::json!({"tool":tool,"door":"panel","txn":call.txn.as_ref().map(TxnId::as_str)}),
    );
    #[cfg(all(test, unix))]
    panel_test_checkpoint(&call, "dispatch", None).await;
    Ok(call)
}

/// The authoritative registry owns both origin and reservation; no unlocked lookup can race the
/// last participant's ending. This checkpoint precedes that authoritative admission in tests.
fn panel_transaction(
    app: &AppState,
    session: &terminal::SessionId,
) -> Result<crate::txns::PanelTxn, crate::txns::PanelAdmissionError> {
    #[cfg(test)]
    after_panel_begin_check();
    app.txns.admit_panel(&app.terminal, session, now_ms())
}

#[cfg(test)]
thread_local! {
    static AFTER_PANEL_BEGIN_CHECK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn after_panel_begin_check() {
    AFTER_PANEL_BEGIN_CHECK.with(|hook| {
        let pause = hook.borrow_mut().take();
        if let Some(pause) = pause {
            pause();
        }
    });
}

async fn panel_call_end(app: &AppState, mut call: PanelCall<'_>, error_kind: Option<&'static str>) {
    call.outcome = Some(error_kind.is_none());
    if error_kind.is_some() {
        if let Some(txn) = &call.txn {
            app.txns.touch(txn, now_ms());
            app.txns.record_failure(txn);
        }
    }
    #[cfg(all(test, unix))]
    panel_test_checkpoint(&call, "before_end", None).await;
    app.audit
        .end(
            call.id,
            now_ms(),
            error_kind.is_none(),
            error_kind,
            crate::mcp::Arrival::Panel,
            None,
            None,
            None,
            None,
            call.txn.as_ref().map(TxnId::as_str),
        )
        .await;
    match error_kind {
        None => publish_panel_call(
            app,
            "call.finished",
            &call.trace,
            serde_json::json!({
                "tool": call.tool,
                "door": "panel",
                "ok": true,
                "txn": call.txn.as_ref().map(TxnId::as_str),
            }),
        ),
        Some(kind) => publish_panel_call(
            app,
            "call.denied",
            &call.trace,
            serde_json::json!({
                "tool": call.tool,
                "door": "panel",
                "ok": false,
                "reason": kind,
                "txn": call.txn.as_ref().map(TxnId::as_str),
            }),
        ),
    }
    let reason = error_kind.map(|_| "the panel operation failed");
    // The registry serializes release + final ending with new admissions. No lock crosses audit
    // or publication, and only the last participant receives the unit's one actual receipt.
    if let Some(receipt) = call.release(reason) {
        #[cfg(all(test, unix))]
        panel_test_checkpoint(&call, "receipt", Some(receipt.to_json())).await;
        panel_txn_audit(app, &receipt.txn, receipt.state, &receipt.purpose).await;
    }
}

/// The durable half of a panel transaction's ending: one begin/end pair the audit can pair, with
/// the purpose on the begin row and the declared state on the end row.
async fn panel_txn_audit(app: &AppState, txn: &TxnId, state: TxnState, purpose: &str) {
    let id = app.audit.next_id();
    let (tool, outcome) = match state {
        TxnState::Committed => ("txn.commit", "committed"),
        TxnState::Aborted => ("txn.abort", "aborted"),
        TxnState::Working => return,
    };
    let args = format!("purpose={purpose}");
    app.audit
        .begin(
            id,
            now_ms(),
            tool,
            "allow",
            crate::mcp::Arrival::Panel,
            None,
            None,
            Some(&args),
            Some(txn.as_str()),
            false,
        )
        .await;
    app.audit
        .end(
            id,
            now_ms(),
            true,
            None,
            crate::mcp::Arrival::Panel,
            None,
            None,
            Some(outcome),
            None,
            Some(txn.as_str()),
        )
        .await;
}

/// Publish one half of a panel call's journal pair, when this process has a journal.
fn publish_panel_call(app: &AppState, kind: &str, trace: &str, payload: serde_json::Value) {
    if let Some(bus) = &app.bus {
        let _ = bus.publish_traced(
            summrise_bus::Plane::Control,
            kind,
            None,
            Some(trace),
            payload,
        );
    }
}

/// What a panel handler answers when its own audit line cannot be written: the operation did not
/// run, and the refusal says why without pretending the device is broken.
fn panel_not_audited() -> Response {
    error_response(
        StatusCode::INTERNAL_SERVER_ERROR,
        "audit_unwritable",
        Some(
            "the device's event log could not be written, so the operation was not run".to_owned(),
        ),
    )
}

async fn panel_terminal_create(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Json(raw_body): Json<serde_json::Value>,
) -> Response {
    let body: PanelTerminalCreate = match serde_json::from_value(raw_body.clone()) {
        Ok(body) => body,
        Err(error) => {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_body",
                Some(error.to_string()),
            )
        }
    };
    let binding = page_api_binding_body(&method, &uri, Some(&raw_body));
    if !panel_terminal_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let kind = match terminal::Kind::parse(&body.kind) {
        Ok(kind) => kind,
        Err(error) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_kind",
                Some(error.to_string()),
            )
        }
    };
    let target = match kind {
        terminal::Kind::Pty => terminal::CreateTarget::Pty {
            shell: body.shell.as_deref(),
        },
        terminal::Kind::Serial => {
            let Some(port) = body.port.as_deref().filter(|port| !port.is_empty()) else {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    "serial_needs_port",
                    Some("kind serial needs a port, e.g. COM3".to_owned()),
                );
            };
            let mut serial = terminal::SerialTarget::new(port);
            if let Some(baud) = body.baud {
                serial.baud = baud;
            }
            terminal::CreateTarget::Serial(serial)
        }
        terminal::Kind::Ssh => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "ssh_not_in_panel",
                Some("the panel opens ptys and serial lines only".to_owned()),
            )
        }
    };
    let call = match panel_call_begin(&app, "terminal.create", None).await {
        Ok(call) => call,
        Err(error) => return error.response(),
    };
    match app
        .terminal
        .create(Holder::panel(), None, target, 24, 80)
        .await
    {
        Ok(id) => {
            panel_call_end(&app, call, None).await;
            Json(serde_json::json!({
                "id": id.as_str(),
                "kind": kind.as_str(),
            }))
            .into_response()
        }
        Err(error) => {
            panel_call_end(&app, call, Some("refused")).await;
            error_response(
                StatusCode::BAD_REQUEST,
                "terminal_create_refused",
                Some(error.to_string()),
            )
        }
    }
}

async fn panel_terminal_write(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(raw_body): Json<serde_json::Value>,
) -> Response {
    let body: PanelTerminalWrite = match serde_json::from_value(raw_body.clone()) {
        Ok(body) => body,
        Err(error) => {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_body",
                Some(error.to_string()),
            )
        }
    };
    let binding = page_api_binding_body(&method, &uri, Some(&raw_body));
    if !panel_terminal_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let Some(id) = terminal::SessionId::parse(&id) else {
        return error_response(StatusCode::BAD_REQUEST, "invalid_session", None);
    };
    let call = match panel_call_begin(&app, "terminal.write", Some(&id)).await {
        Ok(call) => call,
        Err(error) => return error.response(),
    };
    match app.terminal.write(&id, body.data.as_bytes()).await {
        Ok(written) => {
            panel_call_end(&app, call, None).await;
            Json(serde_json::json!({ "written": written })).into_response()
        }
        Err(error) => {
            panel_call_end(&app, call, Some("refused")).await;
            error_response(
                StatusCode::BAD_REQUEST,
                "terminal_write_refused",
                Some(error.to_string()),
            )
        }
    }
}

/// `POST /api/terminal/:id/resize`: the browser's grid, so a full-screen program draws correctly.
async fn panel_terminal_resize(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(raw_body): Json<serde_json::Value>,
) -> Response {
    let body: PanelTerminalResize = match serde_json::from_value(raw_body.clone()) {
        Ok(body) => body,
        Err(error) => {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_body",
                Some(error.to_string()),
            )
        }
    };
    let binding = page_api_binding_body(&method, &uri, Some(&raw_body));
    if !panel_terminal_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let Some(id) = terminal::SessionId::parse(&id) else {
        return error_response(StatusCode::BAD_REQUEST, "invalid_session", None);
    };
    let call = match panel_call_begin(&app, "terminal.resize", Some(&id)).await {
        Ok(call) => call,
        Err(error) => return error.response(),
    };
    match app.terminal.resize(&id, body.rows, body.cols).await {
        Ok(()) => {
            panel_call_end(&app, call, None).await;
            Json(serde_json::json!({ "resized": true })).into_response()
        }
        Err(error) => {
            panel_call_end(&app, call, Some("refused")).await;
            error_response(
                StatusCode::BAD_REQUEST,
                "terminal_resize_refused",
                Some(error.to_string()),
            )
        }
    }
}

/// The panel's read answer: the lossy text, and the bytes a terminal replays.
///
/// Both are always present so a client chooses: `text` is what a person reads in a log, and
/// `data_base64` is what an emulator must be fed, because a multi-byte character split by the
/// cursor is two U+FFFD in the text and intact in the bytes.
fn panel_read_answer(answer: &terminal::ReadAnswer) -> serde_json::Value {
    serde_json::json!({
        "text": String::from_utf8_lossy(&answer.data),
        "data_base64": base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            &answer.data,
        ),
        "cursor": answer.cursor,
        "alive": answer.alive,
        "exit_code": answer.end.exit_code,
        "signal": answer.end.signal,
    })
}

async fn panel_terminal_read(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    axum::extract::Path(id): axum::extract::Path<String>,
    Query(query): Query<PanelTerminalRead>,
) -> Response {
    let binding = page_api_binding(&method, &uri);
    if !panel_terminal_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let Some(id) = terminal::SessionId::parse(&id) else {
        return error_response(StatusCode::BAD_REQUEST, "invalid_session", None);
    };
    let call = match panel_call_begin(&app, "terminal.read", Some(&id)).await {
        Ok(call) => call,
        Err(error) => return error.response(),
    };
    let wait = Duration::from_millis(query.wait_ms.unwrap_or(0).min(30_000));
    match app
        .terminal
        .read_wait(&id, query.cursor.unwrap_or(0), wait)
        .await
    {
        Ok(answer) => {
            panel_call_end(&app, call, None).await;
            Json(panel_read_answer(&answer)).into_response()
        }
        Err(error) => {
            panel_call_end(&app, call, Some("refused")).await;
            error_response(
                StatusCode::BAD_REQUEST,
                "terminal_read_refused",
                Some(error.to_string()),
            )
        }
    }
}

async fn panel_terminal_close(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Response {
    let binding = page_api_binding(&method, &uri);
    if !panel_terminal_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let Some(id) = terminal::SessionId::parse(&id) else {
        return error_response(StatusCode::BAD_REQUEST, "invalid_session", None);
    };
    let call = match panel_call_begin(&app, "terminal.close", Some(&id)).await {
        Ok(call) => call,
        Err(error) => return error.response(),
    };
    match app.terminal.close(&id).await {
        Ok(()) => {
            // The transaction ends here too: the close is this request's operation, and
            // The final registry release keeps the snapshot when the session is gone.
            panel_call_end(&app, call, None).await;
            Json(serde_json::json!({ "closed": true })).into_response()
        }
        Err(error) => {
            panel_call_end(&app, call, Some("refused")).await;
            error_response(
                StatusCode::BAD_REQUEST,
                if matches!(&error, terminal::PtyError::UnknownSession { .. }) {
                    "unknown_session"
                } else {
                    "terminal_close_refused"
                },
                Some(error.to_string()),
            )
        }
    }
}

#[derive(Deserialize)]
struct PanelBrowserOpen {
    url: Option<String>,
    session: Option<String>,
}

#[derive(Deserialize)]
struct PanelBrowserNavigate {
    target: Option<String>,
    url: Option<String>,
    session: Option<String>,
}

#[derive(Deserialize)]
struct PanelBrowserTarget {
    target: Option<String>,
    session: Option<String>,
}

/// The Browser gate is deliberately identical to Terminal's: the listener is loopback, and a
/// request that reached this handler another way still needs this boot's panel token or a
/// verified C1 principal bound to this request.
fn panel_browser_allowed(
    app: &AppState,
    peer: SocketAddr,
    headers: &HeaderMap,
    request: &crate::principal::RequestBinding<'_>,
) -> bool {
    peer.ip().is_loopback() && app.panel_authorized_or_principal(headers, request)
}

fn panel_browser_value(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

/// A work id names a recorded device-scope transaction, never a terminal session. The spelling check
/// is only a namespace split — the id must still resolve through the registry or the audit to be
/// "known"; a plausible but unrecorded `work-<boot>-<n>` stays unknown.
fn work_session_id(id: &str) -> Option<WorkSessionId> {
    id.starts_with("work-").then(|| WorkSessionId::new(id))
}

fn panel_session_known(app: &AppState, session: &str) -> bool {
    if let Some(work) = work_session_id(session) {
        if app.txns.working_on_work(&work).is_some() {
            return true;
        }
        return read_audit_tail(&app.data.join("events.jsonl"), panel::TIMELINE_LINES)
            .ok()
            .map(|tail| {
                let txns = txn_facts(app, Some(&tail.lines), now_ms().max(0) as u64);
                txns.iter()
                    .any(|txn| txn.work_session.as_deref() == Some(session))
            })
            .unwrap_or(false);
    }
    app.terminal
        .list()
        .iter()
        .any(|entry| entry.id.as_str() == session)
        || app
            .txns
            .working()
            .iter()
            .any(|txn| txn.session().is_some_and(|entry| entry.as_str() == session))
        || read_audit_tail(&app.data.join("events.jsonl"), panel::TIMELINE_LINES)
            .ok()
            .map(|tail| {
                let txns = txn_facts(app, Some(&tail.lines), now_ms().max(0) as u64);
                txns.iter()
                    .any(|txn| txn.session.as_deref() == Some(session))
            })
            .unwrap_or(false)
}

fn panel_browser_scope<'a>(
    app: &AppState,
    value: Option<&'a str>,
) -> Result<Option<&'a str>, Box<Response>> {
    let Some(session) = panel_browser_value(value) else {
        return Err(Box::new(error_response(
            StatusCode::BAD_REQUEST,
            "invalid_session",
            None,
        )));
    };
    if session == "machine" {
        return Ok(None);
    }
    // A work id records whose browser/files calls they were; it is never a browser target's owner.
    if work_session_id(session).is_some() {
        return Err(Box::new(error_response(
            StatusCode::NOT_FOUND,
            "unknown_session",
            None,
        )));
    }
    if panel_session_known(app, session) {
        Ok(Some(session))
    } else {
        Err(Box::new(error_response(
            StatusCode::NOT_FOUND,
            "unknown_session",
            None,
        )))
    }
}

/// A target's explicit owner is Session evidence without a Terminal, working transaction, or audit
/// row. Keep the existing evidence check for every other target so its refusal semantics do not move.
fn panel_browser_scope_for_target<'a>(
    app: &AppState,
    value: Option<&'a str>,
    target: &str,
) -> Result<Option<&'a str>, Box<Response>> {
    let Some(session) = panel_browser_value(value) else {
        return Err(Box::new(error_response(
            StatusCode::BAD_REQUEST,
            "invalid_session",
            None,
        )));
    };
    if session == "machine" {
        return Ok(None);
    }
    if app.browser.target_owned_by(target, session) {
        Ok(Some(session))
    } else {
        panel_browser_scope(app, Some(session))
    }
}

async fn panel_browser_target(
    app: &AppState,
    target: &str,
    session: Option<&str>,
) -> Result<(), Box<Response>> {
    app.browser
        .validate_target_for_session(target, session)
        .await
        .map_err(|error| Box::new(panel_browser_error_response(error)))
}

fn panel_browser_error(error: browser::BrowserError) -> (StatusCode, &'static str, String) {
    let detail = error.to_string();
    match error {
        browser::BrowserError::UnknownTarget => (StatusCode::NOT_FOUND, "unknown_target", detail),
        browser::BrowserError::TargetSessionMismatch => {
            (StatusCode::FORBIDDEN, "target_session_mismatch", detail)
        }
        browser::BrowserError::Stopped => (StatusCode::CONFLICT, "browser_stopped", detail),
        _ => (StatusCode::BAD_GATEWAY, "browser_unavailable", detail),
    }
}

fn panel_browser_error_response(error: browser::BrowserError) -> Response {
    let (status, code, detail) = panel_browser_error(error);
    error_response(status, code, Some(detail))
}

fn panel_browser_error_kind(error: &browser::BrowserError) -> &'static str {
    if matches!(error, browser::BrowserError::UnknownTarget) {
        "refused"
    } else {
        "failed"
    }
}

/// Match Console's BrowserPane: Chrome's own pages and non-page targets cannot be driven or shown
/// as a workspace tab, even though Chrome includes them in `/json/list`.
fn panel_browser_targets(targets: &[browser::TargetInfo]) -> Vec<serde_json::Value> {
    const INTERNAL_SCHEMES: [&str; 5] = [
        "chrome://",
        "chrome-untrusted://",
        "devtools://",
        "edge://",
        "about:",
    ];
    targets
        .iter()
        .filter(|target| {
            target.kind == "page"
                && !INTERNAL_SCHEMES
                    .iter()
                    .any(|scheme| target.url.to_lowercase().starts_with(scheme))
        })
        .map(|target| {
            serde_json::json!({
                "id": target.id,
                "title": target.title,
                "url": target.url,
                "type": target.kind,
            })
        })
        .collect()
}

fn panel_browser_cast_json(target: &str, frame: &browser::CastFrame) -> serde_json::Value {
    let padding = frame
        .data
        .as_bytes()
        .iter()
        .rev()
        .take_while(|byte| **byte == b'=')
        .count();
    let bytes = (frame.data.len() / 4)
        .saturating_mul(3)
        .saturating_sub(padding);
    serde_json::json!({
        "target": target,
        "data": frame.data,
        "bytes": bytes,
        "at_ms": frame.at_ms,
        "stream": true,
    })
}

fn panel_browser_screenshot_json(
    target: &str,
    screenshot: &browser::Screenshot,
    at_ms: u64,
) -> serde_json::Value {
    serde_json::json!({
        "target": target,
        "data": screenshot.data,
        "bytes": screenshot.bytes,
        "at_ms": at_ms,
        "stream": false,
    })
}

async fn panel_browser(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Query(query): Query<PanelBrowserTarget>,
) -> Response {
    let binding = page_api_binding(&method, &uri);
    if !panel_browser_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let session = match panel_browser_scope(&app, query.session.as_deref()) {
        Ok(session) => session,
        Err(response) => return *response,
    };
    match app.browser.list_for_session(session).await {
        Ok(targets) => Json(serde_json::json!({
            "targets": panel_browser_targets(&targets),
        }))
        .into_response(),
        Err(error) => panel_browser_error_response(error),
    }
}

async fn panel_browser_open(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Json(raw_body): Json<serde_json::Value>,
) -> Response {
    let body: PanelBrowserOpen = match serde_json::from_value(raw_body.clone()) {
        Ok(body) => body,
        Err(error) => {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_body",
                Some(error.to_string()),
            )
        }
    };
    let binding = page_api_binding_body(&method, &uri, Some(&raw_body));
    if !panel_browser_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let Some(url) = panel_browser_value(body.url.as_deref()) else {
        return error_response(StatusCode::BAD_REQUEST, "invalid_url", None);
    };
    let session = match panel_browser_scope(&app, body.session.as_deref()) {
        Ok(session) => session,
        Err(response) => return *response,
    };
    let call = match panel_call_begin(&app, "browser.open", None).await {
        Ok(call) => call,
        Err(error) => return error.response(),
    };
    match app
        .browser
        .open_owned(url, session.map(str::to_owned))
        .await
    {
        Ok(target) => {
            panel_call_end(&app, call, None).await;
            Json(serde_json::json!({ "target": target, "url": url })).into_response()
        }
        Err(error) => {
            panel_call_end(&app, call, Some(panel_browser_error_kind(&error))).await;
            panel_browser_error_response(error)
        }
    }
}

async fn panel_browser_navigate(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Json(raw_body): Json<serde_json::Value>,
) -> Response {
    let body: PanelBrowserNavigate = match serde_json::from_value(raw_body.clone()) {
        Ok(body) => body,
        Err(error) => {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_body",
                Some(error.to_string()),
            )
        }
    };
    let binding = page_api_binding_body(&method, &uri, Some(&raw_body));
    if !panel_browser_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let Some(target) = panel_browser_value(body.target.as_deref()) else {
        return error_response(StatusCode::BAD_REQUEST, "invalid_target", None);
    };
    let Some(url) = panel_browser_value(body.url.as_deref()) else {
        return error_response(StatusCode::BAD_REQUEST, "invalid_url", None);
    };
    let session = match panel_browser_scope_for_target(&app, body.session.as_deref(), target) {
        Ok(session) => session,
        Err(response) => return *response,
    };
    if let Err(response) = panel_browser_target(&app, target, session).await {
        return *response;
    }
    let call = match panel_call_begin(&app, "browser.navigate", None).await {
        Ok(call) => call,
        Err(error) => return error.response(),
    };
    match app.browser.navigate_for_session(target, url, session).await {
        Ok(()) => {
            panel_call_end(&app, call, None).await;
            Json(serde_json::json!({
                "navigated": true,
                "target": target,
                "url": url,
            }))
            .into_response()
        }
        Err(error) => {
            panel_call_end(&app, call, Some(panel_browser_error_kind(&error))).await;
            panel_browser_error_response(error)
        }
    }
}

async fn panel_browser_close(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Json(raw_body): Json<serde_json::Value>,
) -> Response {
    let body: PanelBrowserTarget = match serde_json::from_value(raw_body.clone()) {
        Ok(body) => body,
        Err(error) => {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_body",
                Some(error.to_string()),
            )
        }
    };
    let binding = page_api_binding_body(&method, &uri, Some(&raw_body));
    if !panel_browser_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let Some(target) = panel_browser_value(body.target.as_deref()) else {
        return error_response(StatusCode::BAD_REQUEST, "invalid_target", None);
    };
    let session = match panel_browser_scope_for_target(&app, body.session.as_deref(), target) {
        Ok(session) => session,
        Err(response) => return *response,
    };
    if let Err(response) = panel_browser_target(&app, target, session).await {
        return *response;
    }
    let call = match panel_call_begin(&app, "browser.close", None).await {
        Ok(call) => call,
        Err(error) => return error.response(),
    };
    match app.browser.close_for_session(target, session).await {
        Ok(()) => {
            panel_call_end(&app, call, None).await;
            Json(serde_json::json!({ "closed": true, "target": target })).into_response()
        }
        Err(error) => {
            panel_call_end(&app, call, Some(panel_browser_error_kind(&error))).await;
            panel_browser_error_response(error)
        }
    }
}

async fn panel_browser_stop(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
) -> Response {
    let binding = page_api_binding(&method, &uri);
    if !panel_browser_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let call = match panel_call_begin(&app, "browser.shutdown", None).await {
        Ok(call) => call,
        Err(error) => return error.response(),
    };
    let stopped = app.browser.shutdown().await;
    panel_call_end(&app, call, None).await;
    Json(serde_json::json!({ "stopped": stopped })).into_response()
}

async fn panel_browser_cast(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Query(query): Query<PanelBrowserTarget>,
) -> Response {
    let binding = page_api_binding(&method, &uri);
    if !panel_browser_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let Some(target) = panel_browser_value(query.target.as_deref()) else {
        return error_response(StatusCode::BAD_REQUEST, "invalid_target", None);
    };
    let session = match panel_browser_scope_for_target(&app, query.session.as_deref(), target) {
        Ok(session) => session,
        Err(response) => return *response,
    };
    if let Err(response) = panel_browser_target(&app, target, session).await {
        return *response;
    }
    match app.browser.cast_for_session(target, session).await {
        Ok(frame) => Json(panel_browser_cast_json(target, &frame)).into_response(),
        Err(error) => panel_browser_error_response(error),
    }
}

async fn panel_browser_screenshot(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Query(query): Query<PanelBrowserTarget>,
) -> Response {
    let binding = page_api_binding(&method, &uri);
    if !panel_browser_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let Some(target) = panel_browser_value(query.target.as_deref()) else {
        return error_response(StatusCode::BAD_REQUEST, "invalid_target", None);
    };
    let session = match panel_browser_scope_for_target(&app, query.session.as_deref(), target) {
        Ok(session) => session,
        Err(response) => return *response,
    };
    if let Err(response) = panel_browser_target(&app, target, session).await {
        return *response;
    }
    match app.browser.screenshot_for_session(target, session).await {
        Ok(screenshot) => Json(panel_browser_screenshot_json(
            target,
            &screenshot,
            now_ms().max(0) as u64,
        ))
        .into_response(),
        Err(error) => panel_browser_error_response(error),
    }
}

async fn panel_browser_cast_stop(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Json(raw_body): Json<serde_json::Value>,
) -> Response {
    let body: PanelBrowserTarget = match serde_json::from_value(raw_body.clone()) {
        Ok(body) => body,
        Err(error) => {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_body",
                Some(error.to_string()),
            )
        }
    };
    let binding = page_api_binding_body(&method, &uri, Some(&raw_body));
    if !panel_browser_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let Some(target) = panel_browser_value(body.target.as_deref()) else {
        return error_response(StatusCode::BAD_REQUEST, "invalid_target", None);
    };
    let session = match panel_browser_scope_for_target(&app, body.session.as_deref(), target) {
        Ok(session) => session,
        Err(response) => return *response,
    };
    if let Err(response) = panel_browser_target(&app, target, session).await {
        return *response;
    }
    let stopped = app.browser.cast_stop(target).await;
    Json(serde_json::json!({ "stopped": stopped, "target": target })).into_response()
}

/// The panel's enrollment request, as the page sends it. `force` and `allow_plaintext` are the two
/// operator decisions the form exposes; the URL/code rules are `enroll`'s, not duplicated here.
#[derive(Deserialize)]
struct PanelEnroll {
    console_url: String,
    code: String,
    force: Option<bool>,
    allow_plaintext: Option<bool>,
}

/// `POST /api/enroll`: enrol this machine with the one-time code the console minted for it.
///
/// Three gates, in this order: the peer must be loopback (the listener already binds there; this also
/// refuses a request that arrived through something else), the header must carry this boot's panel
/// token, and only then does `enroll` parse the URL and the code. The body is parsed by the extractor
/// before those checks, but nothing is contacted, signed, or written until all three pass.
///
/// The answer is the device id and nothing else: the console token a registration returns is written
/// to disk and never echoed.
async fn enroll_from_panel(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Json(raw_body): Json<serde_json::Value>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let request: PanelEnroll = match serde_json::from_value(raw_body.clone()) {
        Ok(request) => request,
        Err(error) => {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_body",
                Some(error.to_string()),
            )
        }
    };
    let binding = page_api_binding_body(&method, &uri, Some(&raw_body));
    if !app.panel_authorized_or_principal(&headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }

    let invocation = crate::enroll::EnrollInvocation {
        console_url: request.console_url,
        code: request.code,
        data: app.data.clone(),
        force: request.force.unwrap_or(false),
        allow_plaintext: request.allow_plaintext.unwrap_or(false),
    };
    match crate::enroll::enroll(&invocation).await {
        Ok(enrollment) => {
            // The app builds its console link at boot. Under the launcher, exit so the supervisor
            // restarts it with the link that was just written; standalone, say so instead of dying.
            //
            // The answer is built before the hook is asked. The hook's delay is what lets the tiny
            // response reach the page; the handler cannot observe the body's flush itself, so the
            // delay is the stated mechanism, not a guarantee.
            let restarting = app.supervised;
            let answer = Json(serde_json::json!({ "id": enrollment.id, "restarting": restarting }))
                .into_response();
            if restarting {
                (app.restart)();
            }
            answer
        }
        // The operator reads the device's own sentence; the panel invents none.
        Err(error) => sentence_response(StatusCode::BAD_REQUEST, &error.to_string()),
    }
}

/// The rendered panel's enrollment form. A browser form cannot set the JSON route's header, so the
/// token travels in a hidden field; `force` and `allow_plaintext` are checkboxes, whose submitted
/// value is `on` (or absent), not a JSON boolean.
#[derive(Deserialize, Serialize)]
struct PanelEnrollForm {
    /// Optional so a missing field is the page's `usage` banner, not axum's plain 422: every
    /// failure of this form has a redirect to explain it.
    console_url: Option<String>,
    code: Option<String>,
    force: Option<String>,
    allow_plaintext: Option<String>,
    /// This boot's panel token, rendered into the form. A cross-site page cannot read it.
    panel_token: Option<String>,
}

/// The rendered panel's "Check for updates now" form. Only the panel token travels; the source and
/// the release policy stay in the scheduler.
#[derive(Deserialize, Serialize)]
struct PanelUpdateForm {
    /// This boot's panel token, rendered into the form. A cross-site page cannot read it.
    panel_token: Option<String>,
}

const PANEL_TXN_ABORT_REASON: &str = "ended from the device panel";

/// `POST /api/panel/update`: ask the scheduler to check now.
///
/// The gates are the enrollment form's: loopback and this boot's panel token. The answer is a
/// redirect so a reload does not repeat the request; the scheduler consumes the file within one
/// poll and writes the result into `state.json`, which the Updates card reads. A refusal answers
/// an HTML page with the reason and the way back, because the caller is a browser form.
async fn panel_update(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Form(form): Form<PanelUpdateForm>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let form_value = serde_json::to_value(&form).unwrap_or(serde_json::Value::Null);
    let binding = page_api_binding_body(&method, &uri, Some(&form_value));
    let authorized = app.panel_authorized(&headers)
        || form
            .panel_token
            .as_deref()
            .is_some_and(|presented| app.panel_token_matches(presented))
        || app.panel_principal_admitted(&headers, &binding);
    if !authorized {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }
    let fail = |status: StatusCode, reason: String| {
        (
            status,
            Html(panel::update_error_page(&reason).into_string()),
        )
            .into_response()
    };
    match crate::update_source::UpdateSource::load(&app.data) {
        Ok(Some(_)) => match std::fs::write(
            app.data.join(crate::update_source::REQUEST_FILE),
            b"manual\n",
        ) {
            Ok(()) => Redirect::to("/panel#updates").into_response(),
            Err(error) => fail(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("The update request could not be written: {error}."),
            ),
        },
        Ok(None) => fail(
            StatusCode::BAD_REQUEST,
            "No update source is configured on this device.".to_owned(),
        ),
        Err(error) => fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("The update source could not be read: {error}."),
        ),
    }
}

/// `POST /panel/enroll`: the form half of `/api/enroll`, with the same gates and the same
/// [`crate::enroll::enroll`] call. The answer is a redirect, not a body, so a reload cannot repeat
/// the write and the page remains a server-rendered read.
async fn enroll_from_panel_form(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Form(form): Form<PanelEnrollForm>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let form_value = serde_json::to_value(&form).unwrap_or(serde_json::Value::Null);
    let binding = page_api_binding_body(&method, &uri, Some(&form_value));
    let authorized = app.panel_authorized(&headers)
        || form
            .panel_token
            .as_deref()
            .is_some_and(|presented| app.panel_token_matches(presented))
        || app.panel_principal_admitted(&headers, &binding);
    if !authorized {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }

    let console_url = form.console_url.as_deref().unwrap_or("").trim().to_owned();
    let code = form.code.as_deref().unwrap_or("").trim().to_owned();
    if console_url.is_empty() || code.is_empty() {
        return Redirect::to("/panel?error=usage").into_response();
    }

    let invocation = crate::enroll::EnrollInvocation {
        console_url,
        code,
        data: app.data.clone(),
        force: checked(form.force.as_deref()),
        allow_plaintext: checked(form.allow_plaintext.as_deref()),
    };
    match crate::enroll::enroll(&invocation).await {
        Ok(_) => {
            // The answer is built before the hook is asked, exactly like `/api/enroll`: the hook's
            // delay is what lets the browser receive the redirect and issue the follow-up GET.
            let restarting = app.supervised;
            let response = Redirect::to("/panel?enrolled=1").into_response();
            if restarting {
                (app.restart)();
            }
            response
        }
        Err(error) => {
            Redirect::to(&format!("/panel?error={}", enroll_error_code(&error))).into_response()
        }
    }
}

/// A checkbox's form value: present and not an explicit off value. The page submits `on`; `0` and
/// `false` are the spellings a hand-written client might send.
fn checked(value: Option<&str>) -> bool {
    value.is_some_and(|value| {
        let value = value.trim();
        !value.is_empty() && value != "0" && !value.eq_ignore_ascii_case("false")
    })
}

/// The stable code a failed form enrollment redirects with. The page maps the code to a sentence;
/// `/api/enroll` keeps returning `EnrollError`'s own Display text unchanged.
fn enroll_error_code(error: &crate::enroll::EnrollError) -> &'static str {
    use crate::enroll::EnrollError;

    match error {
        EnrollError::Bootstrap(_) => "bootstrap",
        EnrollError::Usage => "usage",
        EnrollError::BadUrl(_) => "bad_url",
        EnrollError::DataDir { .. } => "data_dir",
        EnrollError::Identity(_) => "identity",
        EnrollError::Console { .. } => "console_unreachable",
        EnrollError::Status { .. } => "console_status",
        EnrollError::Refused { .. } => "console_refused",
        EnrollError::BadResponse { .. } => "bad_response",
        EnrollError::ConsoleFile { .. } => "console_file",
        EnrollError::TokenConflict { .. } => "token_conflict",
        EnrollError::Credential(_) => "bad_credential",
        EnrollError::NoConsoleKey => "no_console_key",
        EnrollError::Write { .. } => "write",
        #[cfg(windows)]
        EnrollError::Protect { .. } => "protect",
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

/// The health document: the one answer that needs no token.
#[derive(Serialize)]
struct Health {
    status: &'static str,
    version: String,
    channel: String,
    pid: u32,
    /// Count-only capacity: purposes, sessions and authors are not public health data.
    txns_working: usize,
    txns_max: usize,
    /// The browse broker's mode and health. An unreachable broker is reported as `unavailable`
    /// here; it never changes this endpoint's status or the fields above.
    browse: crate::capabilities::browser::BrowseHealth,
}

/// `GET /api/status`: the lifecycle facts the desktop tray's 30 s poll parses.
#[derive(Serialize)]
struct Status {
    status: &'static str,
    version: String,
    channel: String,
    pid: u32,
    /// The same release under the name the tray's policy reads (`release`, the legacy body's key).
    release: String,
    /// Seconds since the start recorded in `state.json`, or `null` when that stamp is not a time.
    uptime_secs: Option<u64>,
    /// Rows the state document carries that are not `reaped` or `closed`.
    live_sessions: usize,
    /// Count-only capacity, with no transaction declaration or attribution.
    txns_working: usize,
    txns_max: usize,
}

/// The degraded health answer: the process serves, but it is not ready to do its job.
///
/// `reason` always starts with the subsystem that failed (`state: …`), so a prober can branch on the
/// prefix and an operator reads the concrete error rather than a generic "unhealthy".
#[derive(Serialize)]
struct DegradedHealth {
    status: &'static str,
    reason: String,
}

/// The one error shape the surface has; `detail` is for a human, `error` for a client.
#[derive(Serialize)]
struct ErrorBody {
    error: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
}

/// `POST /helper`: the per-user helper says where it listens.
///
/// The body is the helper's port and pid; the token is the one this boot wrote to `ProgramData`, so
/// the only caller that can register is the process running in the logged-in user's session. A
/// registration is not authority: it lets the device *ask* the helper to launch a browser, and the
/// helper still decides what it will do.
#[derive(serde::Deserialize)]
struct HelperRegistration {
    port: u16,
    /// The helper process that registered; the host facts report it and resolve its session.
    pid: u32,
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

fn unauthorized() -> Response {
    error_response(StatusCode::UNAUTHORIZED, "unauthorized", None)
}

fn error_response(status: StatusCode, error: &'static str, detail: Option<String>) -> Response {
    (status, Json(ErrorBody { error, detail })).into_response()
}

/// An error body whose sentence is owned: enrollment refusals are `EnrollError`'s Display, and the
/// panel shows that sentence rather than a second text.
fn sentence_response(status: StatusCode, sentence: &str) -> Response {
    (status, Json(serde_json::json!({ "error": sentence }))).into_response()
}

/// The decision request, as it arrives on the wire.
///
/// The body names a tool and nothing else. Identity (`Owner`), transport (`Loopback`), the
/// destructive bit and the clock are established by the device, not by the caller (fix design F7):
/// a request that tries to carry them is not a request this device understands, and serde refuses it
/// rather than silently ignoring the spoofed fields.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthorizeRequest {
    tool: String,
}

/// The wire form of a [`Decision`]; `core`'s types stay serde-free.
#[derive(Serialize)]
#[serde(tag = "decision", rename_all = "lowercase")]
enum DecisionDto {
    Allow,
    Ask { prompt: String },
    Deny { reason: DenyReasonDto },
}

#[derive(Serialize)]
struct DenyReasonDto {
    /// A stable, renderable value — the console does not match English to find out why.
    kind: &'static str,
    /// The sentence `core` wrote, for a human reading the response.
    detail: String,
}

impl From<Decision> for DecisionDto {
    fn from(decision: Decision) -> Self {
        match decision {
            Decision::Allow => DecisionDto::Allow,
            Decision::Ask { prompt } => DecisionDto::Ask { prompt },
            Decision::Deny { reason } => {
                let kind = match &reason {
                    DenyReason::Anonymous => "anonymous",
                    DenyReason::NoGrant => "no_grant",
                    DenyReason::GrantExpired { .. } => "grant_expired",
                    DenyReason::ToolNotCovered { .. } => "tool_not_covered",
                    DenyReason::DefaultDeny => "default_deny",
                };
                DecisionDto::Deny {
                    reason: DenyReasonDto {
                        kind,
                        detail: reason.to_string(),
                    },
                }
            }
        }
    }
}

/// Read the token once at startup.
///
/// A missing or unusable file is a warning, not a fatal error: health must still answer so a
/// supervisor can report that the process is up. The warning names the path and never the contents.
fn load_token(path: &Path) -> Option<[u8; 32]> {
    match std::fs::read(path) {
        Ok(raw) => match parse_token_file(&raw) {
            Some(token) => Some(token),
            None => {
                eprintln!(
                    "summrise-device: the token file {} does not hold 32 hex-encoded bytes; protected endpoints will answer 401",
                    path.display()
                );
                None
            }
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            eprintln!(
                "summrise-device: the token file {} is missing; protected endpoints will answer 401 until it exists and the app is restarted",
                path.display()
            );
            None
        }
        Err(error) => {
            eprintln!(
                "summrise-device: the token file {} cannot be read ({error}); protected endpoints will answer 401",
                path.display()
            );
            None
        }
    }
}

fn parse_token_file(raw: &[u8]) -> Option<[u8; 32]> {
    let text = std::str::from_utf8(raw).ok()?.trim();

    decode_hex_32(text)
}

fn decode_hex_32(text: &str) -> Option<[u8; 32]> {
    let bytes = text.as_bytes();
    if bytes.len() != 64 {
        return None;
    }

    let mut decoded = [0u8; 32];
    for (decoded_byte, pair) in decoded.iter_mut().zip(bytes.as_chunks::<2>().0) {
        *decoded_byte = (hex_nibble(pair[0])? << 4) | hex_nibble(pair[1])?;
    }

    Some(decoded)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Compare two byte strings without an early exit.
///
/// The length comparison is public (a 32-byte token has a public length); the bytes are folded with
/// `|` so the loop runs the same number of times whatever the first difference is.
fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }

    let mut difference = 0u8;
    for (left, right) in left.iter().zip(right.iter()) {
        difference |= left ^ right;
    }

    difference == 0
}

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }

    let token = token.trim();
    if token.is_empty() {
        None
    } else {
        Some(token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn token_hex() -> String {
        TOKEN.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    struct Fixture {
        /// Kept alive so the config's paths exist for the whole test.
        _dir: TempDir,
        config: Config,
        store: Store,
    }

    fn fixture(label: &str, token_file: Option<&str>) -> Fixture {
        fixture_with_release(label, token_file, None, None, None)
    }

    fn fixture_with_release(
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
        fn app(&self) -> Router {
            self.app_with(None, restart::none())
        }

        /// The same router with an event journal attached, for the tests that read its pair back.
        fn app_with_bus(&self, bus: Option<Arc<summrise_bus::Bus>>) -> Router {
            router_with(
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
            let (app, _browser, txns, _runs) = router_with(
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
        fn app_and_txns_with_browser(
            &self,
            browser: Arc<browser::BrowserRegistry>,
        ) -> (
            Router,
            Arc<browser::BrowserRegistry>,
            Arc<crate::txns::TxnRegistry>,
            Arc<capabilities::runs::Runs>,
        ) {
            router_with_browser(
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
            router_with_browser(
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
            router_with(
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
                let (status, html) = send_raw(app.clone(), peer(get("/panel", None))).await;
                assert_eq!(status, StatusCode::OK);
                let token = panel_meta(&html).expect("the actual panel supplies its boot token");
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
            assert!(html.contains(r#"href="/activity""#), "{html}");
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
                    html.contains(r#"href="/activity""#),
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
            assert!(html.contains(r#"href="/activity""#), "{html}");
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
                assert!(html.contains(r#"href="/activity""#), "{html}");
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
                html.contains(r#"href="/panel#updates""#),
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
                AFTER_PANEL_BEGIN_CHECK.with(|hook| {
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

                let (status, html) = send_raw(app.clone(), loopback(get("/panel", None))).await;
                assert_eq!(status, StatusCode::OK);
                let token = panel_meta(&html).expect("the panel supplies its boot token");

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

                let (status, html) = send_raw(app.clone(), loopback(get("/panel", None))).await;
                assert_eq!(status, StatusCode::OK);
                let token = panel_meta(&html).expect("the panel supplies its boot token");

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

    mod panel_files_api {
        use super::*;

        /// One fixture per test: the app, this boot's panel token, and the workspace the listing is
        /// sandboxed to. Requests are `GET /api/panel/files` with the token in the panel header.
        struct FilesApiFixture {
            app: Router,
            token: String,
            root: PathBuf,
            _fixture: Fixture,
        }

        impl FilesApiFixture {
            async fn new(label: &str) -> Self {
                let fixture = fixture(label, None);
                fixture.store.save(&fixture.store.initial()).unwrap();
                let root = fixture.config.files_root.clone();
                fs::write(root.join("bravo.txt"), b"second").expect("the second file fixture");
                fs::write(root.join("alpha.txt"), b"first").expect("the first file fixture");
                fs::create_dir(root.join("sub")).expect("the subdirectory fixture");
                fs::write(root.join("sub").join("inner.txt"), b"inner")
                    .expect("the nested file fixture");
                let app = fixture.app();
                let (status, html) = send_raw(app.clone(), loopback(get("/panel", None))).await;
                assert_eq!(status, StatusCode::OK, "{html}");
                let token = panel_meta(&html).expect("the panel supplies its boot token");
                Self {
                    app,
                    token,
                    root,
                    _fixture: fixture,
                }
            }

            /// The request the panel's script would send: loopback, this boot's token in the panel
            /// header, and a raw query already carrying its leading `?` (or empty).
            fn request(&self, query: &str, token: Option<&str>, remote: bool) -> Request<Body> {
                let mut request = Request::builder()
                    .method("GET")
                    .uri(format!("/api/panel/files{query}"));
                if let Some(token) = token {
                    request = request.header(PANEL_TOKEN_HEADER, token);
                }
                let mut request = request
                    .body(Body::empty())
                    .expect("the files request builds");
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

            async fn get_raw(&self, query: &str) -> (StatusCode, String) {
                send_raw(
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

        /// The panel names the workspace by its literal label; no response may carry a host path.
        fn assert_no_host_path(body: &str, root: &Path) {
            let root_text = root.to_str().expect("the fixture root is UTF-8");
            assert!(
                !body.contains(root_text),
                "the body carries the absolute root: {body}"
            );
            let host = root
                .parent()
                .and_then(Path::to_str)
                .expect("the fixture directory is UTF-8");
            assert!(
                !body.contains(host),
                "the body carries the host directory: {body}"
            );
        }

        /// The refusal sentences are this API's own fixed vocabulary: the capability's sentence can
        /// name what the filesystem said, so it never reaches the wire.
        const REFUSAL_SENTENCES: [&str; 5] = [
            "the path must stay inside the workspace",
            "the request named an unknown or malformed parameter",
            "the workspace has no such directory",
            "the path is not a directory",
            "the directory has too many entries to list",
        ];

        #[tokio::test]
        async fn panel_files_api_requires_panel_token_and_loopback_peer() {
            let fixture = FilesApiFixture::new("panel-files-auth").await;
            let wrong = "0".repeat(64);

            for token in [None, Some(wrong.as_str())] {
                let (status, value) =
                    send(fixture.app.clone(), fixture.request("", token, false)).await;
                assert_eq!(status, StatusCode::FORBIDDEN, "{value}");
                assert_eq!(value, json!({ "error": "unauthorized" }));
            }

            let (status, value) = send(
                fixture.app.clone(),
                fixture.request("", Some(&fixture.token), true),
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{value}");
            assert_eq!(value, json!({ "error": "loopback_only" }));
        }

        #[tokio::test]
        async fn panel_files_api_lists_the_root_sorted_without_absolute_paths() {
            let fixture = FilesApiFixture::new("panel-files-root").await;
            let (status, body) = fixture.get_raw("").await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the listing is JSON");

            assert_eq!(value["root"], "workspace");
            assert_eq!(value["path"], "", "the empty path lists the root itself");
            assert_eq!(value["truncated"], false);

            let entries = value["entries"].as_array().expect("the entries array");
            let facts: Vec<(&str, &str, u64)> = entries
                .iter()
                .map(|entry| {
                    (
                        entry["name"].as_str().expect("a name"),
                        entry["kind"].as_str().expect("a kind"),
                        entry["len"].as_u64().expect("a length"),
                    )
                })
                .collect();
            assert_eq!(
                facts,
                vec![
                    ("alpha.txt", "file", 5),
                    ("bravo.txt", "file", 6),
                    ("sub", "directory", 0),
                ],
                "the capability sorts by name and kinds are the wire words: {value}"
            );
            assert_no_host_path(&body, &fixture.root);
            assert!(
                !body.contains('\u{FFFD}'),
                "no replacement character stands in for a name: {body}"
            );
            assert!(
                !body.contains("\"content\""),
                "the listing carries no file bytes: {body}"
            );
        }

        #[tokio::test]
        async fn panel_files_api_lists_a_subdirectory_and_echoes_a_normalised_path() {
            let fixture = FilesApiFixture::new("panel-files-sub").await;

            let (status, value) = fixture.get("?path=sub").await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(value["path"], "sub");
            let entries = value["entries"].as_array().expect("the entries array");
            assert_eq!(entries.len(), 1, "{value}");
            assert_eq!(entries[0]["name"], "inner.txt");
            assert_eq!(entries[0]["kind"], "file");
            assert_eq!(entries[0]["len"], 5);

            let (status, value) = fixture.get("?path=./sub/").await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(
                value["path"], "sub",
                "the echo is normalised, not echoed raw"
            );
            assert_eq!(value["entries"][0]["name"], "inner.txt");
        }

        #[tokio::test]
        async fn panel_files_api_refuses_bad_paths_without_host_detail() {
            let fixture = FilesApiFixture::new("panel-files-refusals").await;

            for (query, expected_status, expected_code) in [
                ("?path=..", StatusCode::BAD_REQUEST, "bad_path"),
                ("?path=/etc", StatusCode::BAD_REQUEST, "bad_path"),
                ("?path=a/../../etc", StatusCode::BAD_REQUEST, "bad_path"),
                ("?path=..%2Fetc", StatusCode::BAD_REQUEST, "bad_path"),
                ("?path=a%00b", StatusCode::BAD_REQUEST, "bad_path"),
                ("?path=a%FFb", StatusCode::BAD_REQUEST, "bad_query"),
                ("?path=%", StatusCode::BAD_REQUEST, "bad_query"),
                ("?path=%0", StatusCode::BAD_REQUEST, "bad_query"),
                ("?path=%GG", StatusCode::BAD_REQUEST, "bad_query"),
                ("?path=sub&path=sub", StatusCode::BAD_REQUEST, "bad_query"),
                ("?path=sub&limit=1", StatusCode::BAD_REQUEST, "bad_query"),
                ("?root=shared", StatusCode::BAD_REQUEST, "bad_query"),
                ("?path=missing", StatusCode::NOT_FOUND, "not_found"),
                (
                    "?path=alpha.txt",
                    StatusCode::BAD_REQUEST,
                    "not_a_directory",
                ),
            ] {
                let (status, body) = fixture.get_raw(query).await;
                assert_eq!(status, expected_status, "{query}: {body}");
                let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
                assert_eq!(value["error"], expected_code, "{query}: {value}");
                assert_no_host_path(&body, &fixture.root);
                let detail = value["detail"].as_str().expect("a fixed sentence");
                assert!(
                    REFUSAL_SENTENCES.contains(&detail),
                    "{query}: the capability's own message never reaches the wire: {detail}"
                );
                let mut keys: Vec<&str> = value
                    .as_object()
                    .expect("a refusal object")
                    .keys()
                    .map(String::as_str)
                    .collect();
                keys.sort_unstable();
                assert_eq!(
                    keys,
                    ["detail", "error"],
                    "{query}: the refusal shape is exact: {value}"
                );
            }
        }

        #[cfg(unix)]
        #[tokio::test]
        async fn panel_files_api_refuses_an_escaping_symlink_and_a_non_utf8_name() {
            use std::ffi::OsStr;
            use std::os::unix::ffi::OsStrExt;
            use std::os::unix::fs::symlink;

            let fixture = FilesApiFixture::new("panel-files-hostile").await;
            let outside = fixture._fixture._dir.join("outside");
            fs::create_dir_all(&outside).expect("the outside directory fixture");
            fs::write(outside.join("secret.txt"), b"do not list").expect("the outside secret");
            symlink(&outside, fixture.root.join("escape")).expect("the escaping symlink");
            fs::create_dir(fixture.root.join("odd")).expect("the odd-name directory");
            fs::write(
                fixture
                    .root
                    .join("odd")
                    .join(OsStr::from_bytes(b"bad\xffname")),
                b"x",
            )
            .expect("the non-UTF-8 name fixture");

            // A symlink is listed at its parent as itself; its target is never named or followed.
            let (status, value) = fixture.get("").await;
            assert_eq!(status, StatusCode::OK, "{value}");
            let escape = value["entries"]
                .as_array()
                .expect("the entries array")
                .iter()
                .find(|entry| entry["name"] == "escape")
                .expect("the symlink is listed by its own name");
            assert_eq!(escape["kind"], "other");
            assert_eq!(escape["len"], 0);

            let (status, body) = fixture.get_raw("?path=escape").await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
            assert_eq!(value["error"], "bad_path");
            assert!(
                !body.contains("secret") && !body.contains("outside"),
                "an escaping target is never named: {body}"
            );

            let (status, body) = fixture.get_raw("?path=odd").await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
            assert_eq!(value["error"], "invalid_name");
            assert!(
                !body.contains("bad"),
                "a name that is not UTF-8 is never echoed: {body}"
            );
        }

        #[tokio::test]
        async fn panel_files_api_refuses_a_directory_over_the_cap_instead_of_truncating() {
            let fixture = FilesApiFixture::new("panel-files-cap").await;
            let many = fixture.root.join("many");
            fs::create_dir(&many).expect("the oversized directory fixture");
            for index in 0..=capabilities::files::MAX_LIST_ENTRIES {
                fs::write(many.join(format!("entry-{index:05}.txt")), b"")
                    .expect("an entry fixture");
            }

            let (status, body) = fixture.get_raw("?path=many").await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
            assert_eq!(value["error"], "too_many_entries");
            assert!(
                value.get("entries").is_none(),
                "a refused listing carries no prefix: {value}"
            );
            assert!(
                !body.contains("entry-"),
                "no partial listing leaks out: {body}"
            );
        }

        #[tokio::test]
        async fn panel_files_api_answer_is_bounded_and_has_no_read_or_write_fields() {
            let fixture = FilesApiFixture::new("panel-files-bounded").await;
            let (status, value) = fixture.get("").await;
            assert_eq!(status, StatusCode::OK, "{value}");

            let object = value.as_object().expect("the answer is an object");
            let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
            keys.sort_unstable();
            assert_eq!(keys, ["entries", "path", "root", "truncated"]);

            let entries = value["entries"].as_array().expect("the entries array");
            assert!(entries.len() <= capabilities::files::MAX_LIST_ENTRIES);
            for entry in entries {
                let mut keys: Vec<&str> = entry
                    .as_object()
                    .expect("an entry is an object")
                    .keys()
                    .map(String::as_str)
                    .collect();
                keys.sort_unstable();
                assert_eq!(
                    keys,
                    ["kind", "len", "name"],
                    "an entry carries no bytes, path or target: {entry}"
                );
            }
        }

        #[tokio::test]
        async fn panel_files_api_never_lists_or_names_the_shared_root() {
            let mut fixture = fixture("panel-files-shared", None);
            fixture.store.save(&fixture.store.initial()).unwrap();
            let shared = fixture._dir.join("shared");
            fs::create_dir_all(&shared).expect("the shared root fixture");
            fs::write(shared.join("operator-secret.txt"), b"shared bytes")
                .expect("the shared secret fixture");
            fixture.config.files_shared_root = Some(shared.clone());
            fs::write(fixture.config.files_root.join("workspace.txt"), b"here")
                .expect("the workspace fixture");

            let app = fixture.app();
            let (status, html) = send_raw(app.clone(), loopback(get("/panel", None))).await;
            assert_eq!(status, StatusCode::OK, "{html}");
            let token = panel_meta(&html).expect("the panel supplies its boot token");
            let request = |query: &str| {
                let request = Request::builder()
                    .method("GET")
                    .uri(format!("/api/panel/files{query}"))
                    .header(PANEL_TOKEN_HEADER, &token)
                    .body(Body::empty())
                    .expect("the files request builds");
                loopback(request)
            };

            let (status, body) = send_raw(app.clone(), request("")).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(
                !body.contains("operator-secret") && !body.contains("shared bytes"),
                "the shared root is neither listed nor read: {body}"
            );
            assert_no_host_path(&body, &fixture.config.files_root);
            assert!(
                !body.contains(shared.to_str().expect("the shared root is UTF-8")),
                "the shared root path is never named: {body}"
            );

            let (status, body) = send_raw(app, request("?root=shared")).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
            assert_eq!(
                value["error"], "bad_query",
                "a root selector is not a parameter this API accepts"
            );
        }

        /// The preview route shares the panel gate and the one-parameter query, but serves bytes.
        impl FilesApiFixture {
            fn preview_request(
                &self,
                query: &str,
                token: Option<&str>,
                remote: bool,
            ) -> Request<Body> {
                let mut request = Request::builder()
                    .method("GET")
                    .uri(format!("/api/panel/files/preview{query}"));
                if let Some(token) = token {
                    request = request.header(PANEL_TOKEN_HEADER, token);
                }
                let mut request = request
                    .body(Body::empty())
                    .expect("the preview request builds");
                if remote {
                    request
                        .extensions_mut()
                        .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 10], 23_456))));
                    request
                } else {
                    loopback(request)
                }
            }

            async fn preview_get(&self, query: &str) -> (StatusCode, Value) {
                send(
                    self.app.clone(),
                    self.preview_request(query, Some(&self.token), false),
                )
                .await
            }

            async fn preview_get_raw(&self, query: &str) -> (StatusCode, String) {
                send_raw(
                    self.app.clone(),
                    self.preview_request(query, Some(&self.token), false),
                )
                .await
            }
        }

        /// The preview's own fixed refusal sentences; the capability's words never reach the wire.
        const PREVIEW_REFUSAL_SENTENCES: [&str; 7] = [
            "the path must stay inside the workspace",
            "the request named an unknown or malformed parameter",
            "the path resolves outside the workspace",
            "the file is not UTF-8 text",
            "the file is too large to preview",
            "the workspace has no such file",
            "the workspace could not be read",
        ];

        #[test]
        fn preview_cap_is_sixty_four_kib() {
            assert_eq!(PREVIEW_MAX_BYTES, 64 * 1024);
        }

        #[tokio::test]
        async fn preview_requires_panel_token_and_loopback_peer() {
            let fixture = FilesApiFixture::new("panel-preview-auth").await;
            let wrong = "0".repeat(64);

            for token in [None, Some(wrong.as_str())] {
                let (status, value) = send(
                    fixture.app.clone(),
                    fixture.preview_request("?path=alpha.txt", token, false),
                )
                .await;
                assert_eq!(status, StatusCode::FORBIDDEN, "{value}");
                assert_eq!(value, json!({ "error": "unauthorized" }));
            }

            let (status, value) = send(
                fixture.app.clone(),
                fixture.preview_request("?path=alpha.txt", Some(&fixture.token), true),
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{value}");
            assert_eq!(value, json!({ "error": "loopback_only" }));
        }

        #[tokio::test]
        async fn preview_answers_utf8_text_with_the_documented_shape() {
            let fixture = FilesApiFixture::new("panel-preview-utf8").await;
            fs::write(fixture.root.join("hello.txt"), "hello\n").expect("the text fixture");

            let (status, body) = fixture.preview_get_raw("?path=hello.txt").await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the preview is JSON");
            assert_eq!(
                value,
                json!({
                    "root": "workspace",
                    "path": "hello.txt",
                    "encoding": "utf8",
                    "bytes": 6,
                    "truncated": false,
                    "text": "hello\n",
                })
            );
            let mut keys: Vec<&str> = value
                .as_object()
                .expect("the answer is an object")
                .keys()
                .map(String::as_str)
                .collect();
            keys.sort_unstable();
            assert_eq!(
                keys,
                ["bytes", "encoding", "path", "root", "text", "truncated"]
            );
            assert_no_host_path(&body, &fixture.root);
            assert!(
                !body.contains("write") && !body.contains("content"),
                "a preview carries no write field or second byte field: {body}"
            );
        }

        #[tokio::test]
        async fn preview_echoes_a_normalised_path() {
            let fixture = FilesApiFixture::new("panel-preview-path").await;
            let (status, value) = fixture.preview_get("?path=./sub/inner.txt").await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(value["root"], "workspace");
            assert_eq!(value["path"], "sub/inner.txt");
            assert_eq!(value["text"], "inner");
            assert_eq!(value["bytes"], 5);
            assert_eq!(value["truncated"], false);
        }

        #[tokio::test]
        async fn preview_truncates_a_file_over_the_cap() {
            let fixture = FilesApiFixture::new("panel-preview-cap").await;
            let content = "a".repeat(PREVIEW_MAX_BYTES + 16);
            fs::write(fixture.root.join("big.txt"), &content).expect("the oversized fixture");

            let (status, body) = fixture.preview_get_raw("?path=big.txt").await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the preview is JSON");
            assert_eq!(value["path"], "big.txt");
            assert_eq!(value["encoding"], "utf8");
            assert_eq!(value["bytes"], PREVIEW_MAX_BYTES);
            assert_eq!(value["truncated"], true);
            assert_eq!(
                value["text"].as_str().expect("text is a string").len(),
                PREVIEW_MAX_BYTES
            );
            assert_eq!(value["text"], "a".repeat(PREVIEW_MAX_BYTES));
            assert_no_host_path(&body, &fixture.root);
        }

        #[tokio::test]
        async fn preview_refuses_non_utf8_content_as_not_text() {
            let fixture = FilesApiFixture::new("panel-preview-not-text").await;
            fs::write(fixture.root.join("binary.bin"), b"ok\xff\xfe").expect("the binary fixture");

            let (status, body) = fixture.preview_get_raw("?path=binary.bin").await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
            assert_eq!(value["error"], "not_text");
            assert!(
                PREVIEW_REFUSAL_SENTENCES.contains(&value["detail"].as_str().expect("a sentence")),
                "the fixed vocabulary is used, not the capability's words: {value}"
            );
            let mut keys: Vec<&str> = value
                .as_object()
                .expect("a refusal object")
                .keys()
                .map(String::as_str)
                .collect();
            keys.sort_unstable();
            assert_eq!(keys, ["detail", "error"], "{value}");
            assert_no_host_path(&body, &fixture.root);
            assert!(!body.contains('\u{FFFD}'), "no byte dump: {body}");
        }

        #[tokio::test]
        async fn preview_refuses_bad_paths_without_host_detail() {
            let fixture = FilesApiFixture::new("panel-preview-refusals").await;

            for (query, expected_status, expected_code) in [
                ("?path=/etc/passwd", StatusCode::BAD_REQUEST, "bad_path"),
                ("?path=..", StatusCode::BAD_REQUEST, "bad_path"),
                ("?path=../alpha.txt", StatusCode::BAD_REQUEST, "bad_path"),
                ("?path=..%2Falpha.txt", StatusCode::BAD_REQUEST, "bad_path"),
                (
                    "?path=sub/../../alpha.txt",
                    StatusCode::BAD_REQUEST,
                    "bad_path",
                ),
                ("?path=a%00b", StatusCode::BAD_REQUEST, "bad_path"),
                ("?path=sub", StatusCode::BAD_REQUEST, "bad_path"),
                ("?path=", StatusCode::BAD_REQUEST, "bad_path"),
                ("?path=a%FFb", StatusCode::BAD_REQUEST, "bad_query"),
                ("?path=%", StatusCode::BAD_REQUEST, "bad_query"),
                ("?path=%GG", StatusCode::BAD_REQUEST, "bad_query"),
                (
                    "?path=alpha.txt&path=bravo.txt",
                    StatusCode::BAD_REQUEST,
                    "bad_query",
                ),
                (
                    "?path=alpha.txt&limit=1",
                    StatusCode::BAD_REQUEST,
                    "bad_query",
                ),
                ("?root=shared", StatusCode::BAD_REQUEST, "bad_query"),
                ("?path=missing.txt", StatusCode::NOT_FOUND, "not_found"),
            ] {
                let (status, body) = fixture.preview_get_raw(query).await;
                assert_eq!(status, expected_status, "{query}: {body}");
                let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
                assert_eq!(value["error"], expected_code, "{query}: {value}");
                assert_no_host_path(&body, &fixture.root);
                let detail = value["detail"].as_str().expect("a fixed sentence");
                assert!(
                    PREVIEW_REFUSAL_SENTENCES.contains(&detail),
                    "{query}: the fixed vocabulary is used: {detail}"
                );
                let mut keys: Vec<&str> = value
                    .as_object()
                    .expect("a refusal object")
                    .keys()
                    .map(String::as_str)
                    .collect();
                keys.sort_unstable();
                assert_eq!(keys, ["detail", "error"], "{query}: {value}");
            }
        }

        #[cfg(unix)]
        #[tokio::test]
        async fn preview_refuses_an_escaping_symlink_without_naming_its_target() {
            use std::os::unix::fs::symlink;

            let fixture = FilesApiFixture::new("panel-preview-symlink").await;
            let outside = fixture._fixture._dir.join("outside");
            fs::create_dir_all(&outside).expect("the outside directory fixture");
            fs::write(outside.join("secret.txt"), b"do not read").expect("the outside secret");
            symlink(outside.join("secret.txt"), fixture.root.join("escape"))
                .expect("the escaping file symlink");

            let (status, body) = fixture.preview_get_raw("?path=escape").await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
            assert_eq!(value["error"], "outside_workspace");
            assert!(
                !body.contains("secret.txt")
                    && !body.contains(outside.to_str().expect("the outside path is UTF-8")),
                "the escaping target is never named: {body}"
            );
            assert_no_host_path(&body, &fixture.root);
        }
    }

    /// The bounded diff endpoint: the preview's gate and containment, plus a mandatory `session`
    /// selector. The baseline store is injected into the exact router the requests hit, so these
    /// tests exercise the real handler over HTTP rather than a projection helper.
    mod panel_files_diff_api {
        use super::*;

        fn loopback(mut request: Request<Body>) -> Request<Body> {
            request
                .extensions_mut()
                .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 23_456))));
            request
        }

        struct DiffApiFixture {
            app: Router,
            token: String,
            root: PathBuf,
            baselines: Arc<Baselines>,
            _fixture: Fixture,
        }

        impl DiffApiFixture {
            async fn new(label: &str) -> Self {
                let fixture = fixture(label, None);
                fixture.store.save(&fixture.store.initial()).unwrap();
                let root = fixture.config.files_root.clone();
                fs::create_dir(root.join("notes")).expect("the diff notes directory");
                fs::write(root.join("hello.txt"), b"old line\nhello again\n")
                    .expect("the diff file fixture");
                let baselines = Arc::new(Baselines::new());
                let app = router_with_browser(
                    &fixture.config,
                    fixture.store.clone(),
                    terminal::Limits::default(),
                    None,
                    None,
                    None,
                    restart::none(),
                    Arc::new(PluginHost::load(&fixture.config.data)),
                    None,
                    None,
                    "test",
                    None,
                    Some(Arc::clone(&baselines)),
                    None,
                )
                .0;
                let (status, html) = send_raw(app.clone(), loopback(get("/panel", None))).await;
                assert_eq!(status, StatusCode::OK, "{html}");
                let token = panel_meta(&html).expect("the panel supplies its boot token");
                Self {
                    app,
                    token,
                    root,
                    baselines,
                    _fixture: fixture,
                }
            }

            fn capture(&self, session: &str, path: &str, text: &str, truncated: bool) {
                self.baselines
                    .capture(session, path, text.as_bytes(), true, truncated);
            }

            fn capture_new(&self, session: &str, path: &str) {
                self.baselines.capture(session, path, b"", false, false);
            }

            fn request(&self, query: &str, token: Option<&str>, remote: bool) -> Request<Body> {
                let mut request = Request::builder()
                    .method("GET")
                    .uri(format!("/api/panel/files/diff{query}"));
                if let Some(token) = token {
                    request = request.header(PANEL_TOKEN_HEADER, token);
                }
                let mut request = request
                    .body(Body::empty())
                    .expect("the diff request builds");
                if remote {
                    request
                        .extensions_mut()
                        .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 10], 23_456))));
                    request
                } else {
                    loopback(request)
                }
            }

            async fn get_raw(&self, query: &str) -> (StatusCode, String) {
                send_raw(
                    self.app.clone(),
                    self.request(query, Some(&self.token), false),
                )
                .await
            }
        }

        /// A refusal carries only the fixed error word and its next-action sentence: no line text,
        /// no `lines` field, no normalized path and no host path.
        fn assert_no_diff_bytes(body: &str, secret: &str, root: &Path) {
            assert!(
                !body.contains(secret),
                "a refusal never carries line text: {body}"
            );
            assert!(
                !body.contains("\"lines\""),
                "a refusal carries no diff lines: {body}"
            );
            let root_text = root.to_str().expect("the fixture root is UTF-8");
            assert!(
                !body.contains(root_text),
                "a refusal names no host root: {body}"
            );
        }

        #[test]
        fn diff_max_lines_is_two_hundred() {
            assert_eq!(DIFF_MAX_LINES, 200);
        }

        #[tokio::test]
        async fn a_diff_without_a_baseline_is_an_honest_refusal() {
            let fixture = DiffApiFixture::new("panel-diff-no-baseline").await;
            let (status, body) = fixture.get_raw("?path=hello.txt&session=w-a").await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
            assert_eq!(value["error"], "no_baseline");
            let mut keys = value
                .as_object()
                .expect("an object")
                .keys()
                .cloned()
                .collect::<Vec<_>>();
            keys.sort_unstable();
            assert_eq!(keys, ["detail", "error"], "{body}");
            assert!(
                value["detail"]
                    .as_str()
                    .expect("a next-action sentence")
                    .len()
                    > 20
            );
            assert_no_diff_bytes(&body, "old line", &fixture.root);
        }

        #[tokio::test]
        async fn a_diff_request_for_another_session_returns_no_baseline_and_no_bytes() {
            let fixture = DiffApiFixture::new("panel-diff-cross-session").await;
            const SECRET: &str = "SESSION_ALPHA_PRIVATE_LINE";
            fixture.capture("w-a", "notes/cross.txt", SECRET, false);
            fs::write(fixture.root.join("notes/cross.txt"), b"current line\n")
                .expect("the current file fixture");

            let (status, body) = fixture.get_raw("?path=notes/cross.txt&session=w-b").await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
            assert_eq!(value["error"], "no_baseline");
            assert!(!body.contains(SECRET), "another session's bytes never leak");
            assert!(
                !body.contains("cross.txt"),
                "another session's path never leaks"
            );
            assert_no_diff_bytes(&body, SECRET, &fixture.root);

            // The owning session does get its own diff: the baseline exists, it is simply not
            // visible to a request carrying a different session id.
            let (status, body) = fixture.get_raw("?path=notes/cross.txt&session=w-a").await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(body.contains(SECRET), "{body}");
        }

        #[tokio::test]
        async fn an_over_cap_diff_is_truncated_and_says_so() {
            let fixture = DiffApiFixture::new("panel-diff-line-cap").await;
            let before = (1..=205)
                .map(|line| format!("old {line}\n"))
                .collect::<String>();
            let after = (1..=205)
                .map(|line| format!("new {line}\n"))
                .collect::<String>();
            fixture
                .baselines
                .capture("w-a", "many.txt", before.as_bytes(), true, false);
            fs::write(fixture.root.join("many.txt"), after.as_bytes())
                .expect("the many-line current file");

            let (status, body) = fixture.get_raw("?path=many.txt&session=w-a").await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the diff is JSON");
            assert_eq!(value["schema_version"], 1);
            assert_eq!(value["baseline"], "available");
            assert_eq!(value["new_file"], false);
            assert_eq!(value["truncated"], true, "the 200-line budget cut the view");
            let lines = value["lines"].as_array().expect("a line list");
            assert_eq!(lines.len(), DIFF_MAX_LINES);
            assert!(lines.iter().all(|line| matches!(
                line["kind"].as_str(),
                Some("context") | Some("added") | Some("removed")
            )));
        }

        #[tokio::test]
        async fn a_large_current_file_is_truncated_even_with_few_lines() {
            let fixture = DiffApiFixture::new("panel-diff-after-cap").await;
            fixture.capture("w-a", "big-now.txt", "old line\n", false);
            let big = format!("new line\n{}", "x".repeat(PREVIEW_MAX_BYTES + 1024));
            fs::write(fixture.root.join("big-now.txt"), big.as_bytes())
                .expect("the over-cap current file");

            let (status, body) = fixture.get_raw("?path=big-now.txt&session=w-a").await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the diff is JSON");
            let lines = value["lines"].as_array().expect("a line list");
            assert!(lines.len() < 10, "few lines: {body}");
            assert_eq!(
                value["truncated"], true,
                "the after-side read cap must be OR-ed into the view"
            );
        }

        #[tokio::test]
        async fn a_first_write_baseline_is_reported_as_a_new_file() {
            let fixture = DiffApiFixture::new("panel-diff-new-file").await;
            fixture.capture_new("w-a", "created.txt");
            fs::write(fixture.root.join("created.txt"), b"first line\n")
                .expect("the first version of the file");

            let (status, body) = fixture.get_raw("?path=created.txt&session=w-a").await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the diff is JSON");
            assert_eq!(value["baseline"], "available");
            assert_eq!(
                value["new_file"], true,
                "an existed:false baseline is a new file"
            );
            let lines = value["lines"].as_array().expect("a line list");
            assert_eq!(lines[0]["kind"], "added");
            assert_eq!(lines[0]["text"], "first line");
        }

        #[tokio::test]
        async fn a_diff_refuses_non_utf8_content_without_leaking_bytes() {
            let fixture = DiffApiFixture::new("panel-diff-not-text").await;
            fixture.capture("w-a", "notes/binary.bin", "old line\n", false);
            fs::write(fixture.root.join("notes/binary.bin"), [0xff, 0xfe, 0x80])
                .expect("the binary current file");

            let (status, body) = fixture.get_raw("?path=notes/binary.bin&session=w-a").await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
            assert_eq!(value["error"], "not_text");
            assert!(!body.contains("255") && !body.contains("254") && !body.contains("128"));
            assert_no_diff_bytes(&body, "old line", &fixture.root);
        }

        #[tokio::test]
        async fn a_diff_requires_a_bounded_printable_session() {
            let fixture = DiffApiFixture::new("panel-diff-session").await;
            for query in [
                "?path=hello.txt",
                "?path=hello.txt&session=",
                "?path=hello.txt&session=w%20a",
                "?path=hello.txt&session=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            ] {
                let (status, body) = fixture.get_raw(query).await;
                assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
                let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
                assert_eq!(value["error"], "bad_query", "{body}");
                assert_no_diff_bytes(&body, "old line", &fixture.root);
            }
            fixture.capture("machine", "hello.txt", "old line\n", false);
            let (status, body) = fixture.get_raw("?path=hello.txt&session=machine").await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }

        #[tokio::test]
        async fn the_diff_route_requires_loopback_and_the_panel_token() {
            let fixture = DiffApiFixture::new("panel-diff-auth").await;
            let (status, body) = send_raw(
                fixture.app.clone(),
                fixture.request("?path=hello.txt&session=w-a", None, false),
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
            assert_eq!(value["error"], "unauthorized");
            assert_no_diff_bytes(&body, "old line", &fixture.root);

            let (status, body) = send_raw(
                fixture.app.clone(),
                fixture.request("?path=hello.txt&session=w-a", Some(&fixture.token), true),
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
            assert_eq!(value["error"], "loopback_only");
            assert_no_diff_bytes(&body, "old line", &fixture.root);
        }

        #[tokio::test]
        async fn a_root_selector_is_refused() {
            let fixture = DiffApiFixture::new("panel-diff-root").await;
            for query in [
                "?path=hello.txt&session=w-a&root=shared",
                "?root=shared",
                "?path=hello.txt&path=other.txt&session=w-a",
            ] {
                let (status, body) = fixture.get_raw(query).await;
                assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
                let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
                assert_eq!(value["error"], "bad_query", "{body}");
                assert_no_diff_bytes(&body, "old line", &fixture.root);
            }
        }
    }

    mod panel_browser_api {
        use super::*;

        struct BrowserApiFixture {
            app: Router,
            token: String,
            browser: Arc<browser::BrowserRegistry>,
            terminal: Arc<terminal::PtyRegistry>,
            txns: Arc<crate::txns::TxnRegistry>,
            _fixture: Fixture,
        }

        impl BrowserApiFixture {
            async fn new(label: &str) -> Self {
                let fixture = fixture(label, None);
                let chrome = install_failing_chrome(&fixture);
                Self::with_chrome(fixture, chrome).await
            }

            async fn with_chrome(fixture: Fixture, chrome: PathBuf) -> Self {
                fixture.store.save(&fixture.store.initial()).unwrap();
                let browser = Arc::new(browser::BrowserRegistry::with_chrome(
                    &fixture.config.data,
                    chrome,
                ));
                let (app, routed_browser, txns, _runs) =
                    fixture.app_and_txns_with_browser(Arc::clone(&browser));
                assert!(
                    Arc::ptr_eq(&browser, &routed_browser),
                    "the panel router must retain the exact headless-only fixture registry"
                );
                let terminal = PANEL_TEST_TERMINAL
                    .with(|slot| {
                        slot.borrow_mut()
                            .take()
                            .and_then(|terminal| terminal.upgrade())
                    })
                    .expect("the actual router retains its real terminal service");
                let (status, html) = send_raw(app.clone(), local(get("/panel", None))).await;
                assert_eq!(status, StatusCode::OK);
                let token = panel_meta(&html).expect("the panel supplies its boot token");
                Self {
                    app,
                    token,
                    browser,
                    terminal,
                    txns,
                    _fixture: fixture,
                }
            }

            fn request(
                &self,
                method: &str,
                path: &str,
                body: Option<Value>,
                token: Option<&str>,
                remote: bool,
            ) -> Request<Body> {
                let mut request = Request::builder().method(method).uri(path);
                if let Some(token) = token {
                    request = request.header(PANEL_TOKEN_HEADER, token);
                }
                let mut request = if let Some(body) = body {
                    request
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(body.to_string()))
                        .expect("the request builds")
                } else {
                    request.body(Body::empty()).expect("the request builds")
                };
                if remote {
                    request
                        .extensions_mut()
                        .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 10], 23_456))));
                    request
                } else {
                    local(request)
                }
            }

            async fn call(
                &self,
                method: &str,
                path: &str,
                body: Option<Value>,
            ) -> (StatusCode, Value) {
                send(
                    self.app.clone(),
                    self.request(method, path, body, Some(&self.token), false),
                )
                .await
            }

            async fn session(&self) -> String {
                let (status, value) = self
                    .call(
                        "POST",
                        "/api/terminal/create",
                        Some(json!({"kind": "pty", "shell": "/bin/cat"})),
                    )
                    .await;
                assert_eq!(status, StatusCode::OK, "{value}");
                value["id"].as_str().expect("a live session id").to_owned()
            }

            async fn list(&self, session: &str) -> Vec<String> {
                let (status, value) = self
                    .call(
                        "GET",
                        &format!("/api/panel/browser?session={session}"),
                        None,
                    )
                    .await;
                assert_eq!(status, StatusCode::OK, "{value}");
                value["targets"]
                    .as_array()
                    .expect("targets")
                    .iter()
                    .filter_map(|target| target["id"].as_str().map(str::to_owned))
                    .collect()
            }

            fn audit(&self) -> Vec<Value> {
                fs::read_to_string(self._fixture.config.data.join("events.jsonl"))
                    .unwrap_or_default()
                    .lines()
                    .map(|line| serde_json::from_str(line).unwrap())
                    .collect()
            }
        }

        fn local(mut request: Request<Body>) -> Request<Body> {
            request
                .extensions_mut()
                .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 23_456))));
            request
        }

        /// A fixture-local executable that exits before DevTools answers. It is pinned into an
        /// explicit headless-only registry, so inherited browser environment cannot escape the test.
        fn install_failing_chrome(fixture: &Fixture) -> PathBuf {
            let current = fixture.config.install.join("browser").join("current");
            fs::create_dir_all(&current).expect("the fixture browser directory is creatable");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;

                let chrome = current.join("chrome");
                fs::write(&chrome, "#!/bin/sh\nexit 1\n").expect("the fake Chrome is written");
                fs::set_permissions(&chrome, fs::Permissions::from_mode(0o755))
                    .expect("the fake Chrome is executable");
                chrome
            }
            #[cfg(not(unix))]
            {
                let chrome = current.join("chrome.exe");
                fs::write(&chrome, b"not a Windows executable")
                    .expect("the fake Chrome is written");
                chrome
            }
        }

        #[tokio::test]
        async fn panel_browser_api_requires_panel_token_and_loopback_peer() {
            let fixture = BrowserApiFixture::new("panel-browser-api-auth").await;
            let routes = [
                ("GET", "/api/panel/browser", None),
                (
                    "POST",
                    "/api/panel/browser/open",
                    Some(json!({"url": "https://example.com"})),
                ),
                (
                    "POST",
                    "/api/panel/browser/navigate",
                    Some(json!({"target": "target-a", "url": "https://example.com"})),
                ),
                (
                    "POST",
                    "/api/panel/browser/close",
                    Some(json!({"target": "target-a"})),
                ),
                ("POST", "/api/panel/browser/stop", None),
                ("GET", "/api/panel/browser/cast?target=target-a", None),
                ("GET", "/api/panel/browser/screenshot?target=target-a", None),
                (
                    "POST",
                    "/api/panel/browser/cast/stop",
                    Some(json!({"target": "target-a"})),
                ),
            ];

            for (method, path, body) in routes {
                let (status, value) = send(
                    fixture.app.clone(),
                    fixture.request(method, path, body.clone(), None, false),
                )
                .await;
                assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {value}");
                assert_eq!(value["error"], "panel_only", "{method} {path}: {value}");

                let (status, value) = send(
                    fixture.app.clone(),
                    fixture.request(method, path, body, Some(&fixture.token), true),
                )
                .await;
                assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {value}");
                assert_eq!(value["error"], "panel_only", "{method} {path}: {value}");
            }
        }

        #[tokio::test]
        async fn panel_browser_api_rejects_empty_inputs_before_launching_chrome() {
            let fixture = BrowserApiFixture::new("panel-browser-api-validation").await;
            let cases: [(&str, &str, Option<Value>, &str); 8] = [
                (
                    "POST",
                    "/api/panel/browser/open",
                    Some(json!({"url": "  ", "session": "machine"})),
                    "invalid_url",
                ),
                (
                    "POST",
                    "/api/panel/browser/navigate",
                    Some(json!({"target": "", "url": "https://example.com", "session": "machine"})),
                    "invalid_target",
                ),
                (
                    "POST",
                    "/api/panel/browser/navigate",
                    Some(json!({"target": "target-a", "url": "", "session": "machine"})),
                    "invalid_url",
                ),
                (
                    "POST",
                    "/api/panel/browser/close",
                    Some(json!({"target": "  ", "session": "machine"})),
                    "invalid_target",
                ),
                (
                    "GET",
                    "/api/panel/browser/cast?session=machine",
                    None,
                    "invalid_target",
                ),
                (
                    "GET",
                    "/api/panel/browser/cast?target=&session=machine",
                    None,
                    "invalid_target",
                ),
                (
                    "GET",
                    "/api/panel/browser/screenshot?target=&session=machine",
                    None,
                    "invalid_target",
                ),
                (
                    "POST",
                    "/api/panel/browser/cast/stop",
                    Some(json!({"target": "", "session": "machine"})),
                    "invalid_target",
                ),
            ];

            for (method, path, body, code) in cases {
                let (status, value) = fixture.call(method, path, body).await;
                assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {path}: {value}");
                assert_eq!(value["error"], code, "{method} {path}: {value}");
            }
            assert!(fixture.audit().is_empty(), "validation does not dispatch");
        }

        #[tokio::test]
        async fn panel_browser_api_requires_an_explicit_session_scope() {
            let fixture = BrowserApiFixture::new("panel-browser-api-session-required").await;
            for (method, path, body) in [
                ("GET", "/api/panel/browser".to_owned(), None),
                (
                    "POST",
                    "/api/panel/browser/open".to_owned(),
                    Some(json!({"url": "https://example.com"})),
                ),
                (
                    "POST",
                    "/api/panel/browser/navigate".to_owned(),
                    Some(json!({"target": "target-a", "url": "https://example.com"})),
                ),
                (
                    "POST",
                    "/api/panel/browser/close".to_owned(),
                    Some(json!({"target": "target-a"})),
                ),
                (
                    "GET",
                    "/api/panel/browser/cast?target=target-a".to_owned(),
                    None,
                ),
                (
                    "GET",
                    "/api/panel/browser/screenshot?target=target-a".to_owned(),
                    None,
                ),
                (
                    "POST",
                    "/api/panel/browser/cast/stop".to_owned(),
                    Some(json!({"target": "target-a"})),
                ),
            ] {
                let (status, value) = fixture.call(method, &path, body).await;
                assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {path}: {value}");
                assert_eq!(value["error"], "invalid_session", "{value}");
            }
            assert!(
                fixture.audit().is_empty(),
                "scope validation does not dispatch or audit"
            );
        }

        #[cfg(target_os = "linux")]
        #[tokio::test]
        async fn panel_browser_api_target_ownership_is_sufficient_session_evidence() {
            let Some(chrome) = browser::chrome_or_skip() else {
                return;
            };
            let _gate = browser::launch_gate().await;
            let fixture = BrowserApiFixture::with_chrome(
                fixture("panel-browser-api-owner-only-evidence", None),
                chrome,
            )
            .await;
            let session = "session-owned-only";
            let wrong_session = "session-owned-only-wrong";
            let target = fixture
                .browser
                .open_owned(
                    "data:text/html,<title>ownership only</title>",
                    Some(session.to_owned()),
                )
                .await
                .expect("the registry records target ownership without other Session evidence");

            assert!(
                fixture
                    .terminal
                    .list()
                    .iter()
                    .all(|entry| entry.id.as_str() != session),
                "the owning Session has no live Terminal"
            );
            assert!(
                fixture
                    .txns
                    .working()
                    .iter()
                    .all(|txn| txn.session().map(|entry| entry.as_str()) != Some(session)),
                "the owning Session has no working transaction"
            );
            assert!(
                fixture
                    .audit()
                    .iter()
                    .all(|row| !row.to_string().contains(session)),
                "the owning Session has no audit row"
            );

            let (status, value) = fixture
                .call(
                    "GET",
                    &format!("/api/panel/browser/screenshot?target={target}&session={session}"),
                    None,
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(value["target"], target);
            assert_eq!(value["stream"], false);
            assert!(!value["data"].as_str().expect("screenshot data").is_empty());

            let (status, value) = fixture
                .call(
                    "GET",
                    &format!("/api/panel/browser/cast?target={target}&session={wrong_session}"),
                    None,
                )
                .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{value}");
            assert_eq!(value["error"], "unknown_session", "{value}");
        }

        /// The longest one readiness probe may run before the wait counts it as a miss and samples
        /// again. A probe that parks forever must not eat the whole budget: the deadline bounds the
        /// wait, not a single sample, or a later probe that would have answered never gets a turn.
        const PROBE_SLICE: Duration = Duration::from_secs(2);

        /// Poll a readiness condition until it succeeds or the budget expires. Every probe is
        /// bounded by a slice of the remaining time, so a CDP endpoint that hangs cannot turn a
        /// bounded test into an unbounded one and cannot starve the probes after it; the failure
        /// records the last observation and the poll count.
        async fn wait_for_ready<F, Fut>(
            timeout: Duration,
            interval: Duration,
            mut probe: F,
        ) -> Result<usize, String>
        where
            F: FnMut() -> Fut,
            Fut: std::future::Future<Output = Result<(), String>>,
        {
            let deadline = tokio::time::Instant::now() + timeout;
            let expired = |polls: usize, last: &str| {
                format!(
                    "readiness did not settle within {} ms after {polls} polls; last: {last}",
                    timeout.as_millis()
                )
            };
            let mut polls = 0usize;
            let mut last = "the condition was never sampled".to_owned();
            loop {
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    return Err(expired(polls, &last));
                }
                polls += 1;
                let slice = remaining.min(PROBE_SLICE);
                match tokio::time::timeout(slice, probe()).await {
                    Ok(Ok(())) => return Ok(polls),
                    Ok(Err(reason)) => last = reason,
                    Err(_) => last = format!("the probe did not answer within its {slice:?} slice"),
                }
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    return Err(expired(polls, &last));
                }
                tokio::time::sleep(interval.min(remaining)).await;
            }
        }

        /// Start a screencast and wait for Chrome's first frame before the route asks for one.
        /// The route itself only waits `CAST_WAIT_MS` (2000 ms); a loaded runner can miss that
        /// window even though the endpoint is healthy. Each retry reuses the running reader, so
        /// the bounded loop never weakens the route's own OK/target assertion below.
        #[cfg(target_os = "linux")]
        async fn wait_for_cast_ready(
            browser: &browser::BrowserRegistry,
            target: &str,
        ) -> Result<usize, String> {
            wait_for_ready(
                Duration::from_secs(12),
                Duration::from_millis(100),
                || async move {
                    browser
                        .cast(target)
                        .await
                        .map(|_| ())
                        .map_err(|error| error.to_string())
                },
            )
            .await
        }

        /// A bounded readiness wait must keep polling until the condition arrives; a one-shot
        /// sample would fail here on the third attempt.
        #[tokio::test]
        async fn readiness_wait_polls_until_the_condition_arrives() {
            let attempts = std::sync::Arc::new(AtomicU64::new(0));
            let result = wait_for_ready(Duration::from_secs(2), Duration::from_millis(10), || {
                let attempts = std::sync::Arc::clone(&attempts);
                async move {
                    let seen = attempts.fetch_add(1, Ordering::Relaxed);
                    if seen < 3 {
                        Err("no frame yet".to_owned())
                    } else {
                        Ok(())
                    }
                }
            })
            .await;
            assert_eq!(result, Ok(4), "late readiness is still readiness");
        }

        /// ONE HUNG PROBE MUST NOT EAT THE WHOLE BUDGET. The first sample never answers; if it ran
        /// against the remaining deadline the wait would expire without asking again, even though
        /// the very next sample succeeds. The virtual clock keeps the proof instant.
        #[tokio::test(start_paused = true)]
        async fn a_hung_probe_does_not_starve_the_next_one() {
            let attempts = std::sync::Arc::new(AtomicU64::new(0));
            let result =
                wait_for_ready(Duration::from_secs(12), Duration::from_millis(100), || {
                    let attempts = std::sync::Arc::clone(&attempts);
                    async move {
                        if attempts.fetch_add(1, Ordering::Relaxed) == 0 {
                            std::future::pending::<()>().await;
                        }
                        Ok(())
                    }
                })
                .await;
            assert_eq!(
                result,
                Ok(2),
                "the second probe still gets a turn after a hung first one"
            );
        }

        /// A condition that never arrives must fail closed with its last observation, not pass.
        #[tokio::test]
        async fn readiness_wait_fails_closed_with_the_last_observation() {
            let result = wait_for_ready(
                Duration::from_millis(120),
                Duration::from_millis(10),
                || async { Err::<(), _>("the CDP endpoint is still silent".to_owned()) },
            )
            .await;
            let failure = result.expect_err("a condition that never arrives is a failure");
            assert!(
                failure.contains("the CDP endpoint is still silent"),
                "the last state is recorded: {failure}"
            );
            assert!(
                failure.contains("after"),
                "the poll count is recorded: {failure}"
            );
        }

        #[cfg(target_os = "linux")]
        #[tokio::test]
        async fn panel_browser_api_isolates_targets_by_session_and_machine_work() {
            let Some(chrome) = browser::chrome_or_skip() else {
                return;
            };
            let _gate = browser::launch_gate().await;
            let fixture = BrowserApiFixture::with_chrome(
                fixture("panel-browser-api-owned-targets", None),
                chrome,
            )
            .await;
            let session_a = fixture.session().await;
            let session_b = fixture.session().await;
            let open = |session: &str, title: &str| json!({"url": format!("data:text/html,<title>{title}</title>"), "session": session});
            let (status, value) = fixture
                .call(
                    "POST",
                    "/api/panel/browser/open",
                    Some(open(&session_a, "A")),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{value}");
            let target_a = value["target"].as_str().expect("A target").to_owned();
            let (status, value) = fixture
                .call(
                    "POST",
                    "/api/panel/browser/open",
                    Some(open(&session_b, "B")),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{value}");
            let target_b = value["target"].as_str().expect("B target").to_owned();
            let (status, value) = fixture
                .call(
                    "POST",
                    "/api/panel/browser/open",
                    Some(open("machine", "Machine")),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{value}");
            let machine_target = value["target"].as_str().expect("Machine target").to_owned();
            let pre_change_target = fixture
                .browser
                .open("data:text/html,<title>Pre-change</title>")
                .await
                .expect("an unattributed registry caller opens a tab");

            assert_eq!(fixture.list(&session_a).await, vec![target_a.clone()]);
            assert_eq!(fixture.list(&session_b).await, vec![target_b.clone()]);
            let machine_ids = fixture.list("machine").await;
            assert!(
                machine_ids.contains(&machine_target) && machine_ids.contains(&pre_change_target)
            );
            assert!(!machine_ids.contains(&target_a) && !machine_ids.contains(&target_b));

            for (method, path, body) in [
                (
                    "POST",
                    "/api/panel/browser/navigate".to_owned(),
                    Some(
                        json!({"target": target_a, "url": "data:text/html,<title>cross</title>", "session": session_b}),
                    ),
                ),
                (
                    "POST",
                    "/api/panel/browser/close".to_owned(),
                    Some(json!({"target": target_a, "session": session_b})),
                ),
                (
                    "GET",
                    format!("/api/panel/browser/cast?target={target_a}&session={session_b}"),
                    None,
                ),
                (
                    "GET",
                    format!("/api/panel/browser/screenshot?target={target_a}&session={session_b}"),
                    None,
                ),
            ] {
                let (status, value) = fixture.call(method, &path, body).await;
                assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {value}");
                assert_eq!(value["error"], "target_session_mismatch", "{value}");
            }
            assert_eq!(
                fixture.list(&session_a).await,
                vec![target_a.clone()],
                "cross-Session actions did not touch A"
            );

            // Chrome's first screencast frame can miss the route's 2000 ms window on a loaded
            // runner. Prime the stream under a 12 s bound first; the route still has to answer OK
            // with A's target, so this replaces a race, not an assertion.
            let cast_ready = wait_for_cast_ready(&fixture.browser, &target_a).await;
            assert!(
                cast_ready.is_ok(),
                "Chrome never produced A's first screencast frame: {cast_ready:?}"
            );
            let (status, value) = fixture
                .call(
                    "GET",
                    &format!("/api/panel/browser/cast?target={target_a}&session={session_a}"),
                    None,
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(value["target"], target_a);
            let (status, value) = fixture
                .call(
                    "GET",
                    &format!("/api/panel/browser/screenshot?target={target_a}&session={session_a}"),
                    None,
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(value["target"], target_a);

            let (status, value) = fixture
                .call(
                    "POST",
                    "/api/panel/browser/open",
                    Some(json!({"url": "data:text/html,<title>unknown</title>", "session": "session-missing"})),
                )
                .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{value}");
            assert_eq!(value["error"], "unknown_session");

            let (status, value) = fixture
                .call(
                    "POST",
                    "/api/panel/browser/close",
                    Some(json!({"target": target_b, "session": session_b})),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{value}");
            // Chrome's target list lags Target.closeTarget. Ownership is removed before that list
            // settles, so wait for this exact target in the registry's unfiltered list to disappear.
            let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
            while fixture
                .browser
                .list_existing()
                .await
                .expect("the live Browser target list reads")
                .iter()
                .any(|target| target.id == target_b)
            {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "the closed Browser target did not leave Chrome's unfiltered target list"
                );
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            let (status, value) = fixture
                .call(
                    "POST",
                    "/api/panel/browser/close",
                    Some(json!({"target": target_b, "session": session_b})),
                )
                .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{value}");
            assert_eq!(value["error"], "unknown_target");
        }

        #[cfg(target_os = "linux")]
        #[tokio::test]
        async fn panel_browser_api_stale_read_paused_before_stop_cannot_relaunch_chrome() {
            let Some(chrome) = browser::chrome_or_skip() else {
                return;
            };
            let _gate = browser::launch_gate().await;
            let fixture = BrowserApiFixture::with_chrome(
                fixture("panel-browser-api-stale-read", None),
                chrome,
            )
            .await;
            let (status, value) = fixture
                .call(
                    "POST",
                    "/api/panel/browser/open",
                    Some(
                        json!({"url": "data:text/html,<title>stale</title>", "session": "machine"}),
                    ),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert!(fixture.browser.pid().is_some());

            let entered = Arc::new(tokio::sync::Notify::new());
            let release = Arc::new(tokio::sync::Notify::new());
            let paused_app = fixture.app.clone().layer(middleware::from_fn({
                let entered = Arc::clone(&entered);
                let release = Arc::clone(&release);
                move |request: Request<Body>, next: axum::middleware::Next| {
                    let entered = Arc::clone(&entered);
                    let release = Arc::clone(&release);
                    async move {
                        if request.uri().path() == "/api/panel/browser" {
                            entered.notify_one();
                            release.notified().await;
                        }
                        next.run(request).await
                    }
                }
            }));
            let request = fixture.request(
                "GET",
                "/api/panel/browser?session=machine",
                None,
                Some(&fixture.token),
                false,
            );
            let stale = tokio::spawn(async move { send(paused_app, request).await });
            entered.notified().await;
            let (status, value) = fixture.call("POST", "/api/panel/browser/stop", None).await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert!(fixture.browser.pid().is_none(), "real Stop ended Chrome");
            release.notify_one();
            let (status, value) = stale.await.expect("the stale read finishes");
            assert_eq!(status, StatusCode::CONFLICT, "{value}");
            assert_eq!(value["error"], "browser_stopped");
            assert!(
                fixture.browser.pid().is_none(),
                "the released stale read recreated Chrome"
            );
        }

        #[tokio::test]
        async fn panel_browser_api_maps_launch_failure_and_audits_only_actions() {
            let fixture = BrowserApiFixture::new("panel-browser-api-launch").await;

            let (status, value) = fixture
                .call("GET", "/api/panel/browser?session=machine", None)
                .await;
            assert_eq!(status, StatusCode::CONFLICT, "{value}");
            assert_eq!(value["error"], "browser_stopped");

            let (status, value) = fixture
                .call(
                    "POST",
                    "/api/panel/browser/open",
                    Some(json!({"url": "https://example.com", "session": "machine"})),
                )
                .await;
            assert_eq!(status, StatusCode::BAD_GATEWAY, "{value}");
            assert_eq!(value["error"], "browser_unavailable");
            // Windows' invalid-PE fixture fails at spawn as BrowserError::Spawn ("cannot start ..."),
            // while Unix's script exits as BrowserError::Launch ("the browser did not start: ...").
            #[cfg(unix)]
            assert!(
                value["detail"].as_str().is_some_and(
                    |detail| detail.contains("the browser did not start: chrome exited with")
                ),
                "the launch failure names the browser start: {value}"
            );
            #[cfg(not(unix))]
            assert!(
                value["detail"]
                    .as_str()
                    .is_some_and(|detail| detail.starts_with("cannot start ")),
                "the launch failure names the spawn error: {value}"
            );

            for (method, path, body) in [
                (
                    "POST",
                    "/api/panel/browser/navigate",
                    Some(
                        json!({"target": "target-a", "url": "https://example.com", "session": "machine"}),
                    ),
                ),
                (
                    "POST",
                    "/api/panel/browser/close",
                    Some(json!({"target": "target-a", "session": "machine"})),
                ),
            ] {
                let (status, value) = fixture.call(method, path, body).await;
                assert_eq!(status, StatusCode::CONFLICT, "{method} {path}: {value}");
                assert_eq!(value["error"], "browser_stopped");
            }
            let (status, value) = fixture.call("POST", "/api/panel/browser/stop", None).await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(value["stopped"], false);

            for (method, path, body) in [
                (
                    "GET",
                    "/api/panel/browser/cast?target=target-a&session=machine",
                    None,
                ),
                (
                    "GET",
                    "/api/panel/browser/screenshot?target=target-a&session=machine",
                    None,
                ),
                (
                    "POST",
                    "/api/panel/browser/cast/stop",
                    Some(json!({"target": "target-a", "session": "machine"})),
                ),
            ] {
                let _ = fixture.call(method, path, body).await;
            }

            let audit = fixture.audit();
            let tools: Vec<&str> = audit
                .iter()
                .filter(|line| line["event"] == "begin" && line["transport"] == "panel")
                .filter_map(|line| line["tool"].as_str())
                .collect();
            assert_eq!(
                tools,
                ["browser.open", "browser.shutdown"],
                "polling and cast cleanup leave no audit rows: {audit:?}"
            );
        }

        #[test]
        fn panel_browser_api_maps_unknown_target_and_unavailable_errors() {
            let (status, code, detail) = panel_browser_error(browser::BrowserError::Stopped);
            assert_eq!(status, StatusCode::CONFLICT);
            assert_eq!(code, "browser_stopped");
            assert_eq!(detail, "the browser is stopped; open a tab to start it");

            let (status, code, detail) = panel_browser_error(browser::BrowserError::UnknownTarget);
            assert_eq!(status, StatusCode::NOT_FOUND);
            assert_eq!(code, "unknown_target");
            assert_eq!(
                detail,
                "the target is not an open page in this browser; use browser.list"
            );

            let cases = [
                (
                    browser::BrowserError::ChromeNotFound,
                    "no Chrome, Chromium or Edge was found; install one or set SUMMRISE_CHROME to its executable",
                ),
                (
                    browser::BrowserError::Spawn {
                        path: "/fake/chrome".to_owned(),
                        message: "permission denied".to_owned(),
                    },
                    "cannot start /fake/chrome: permission denied",
                ),
                (
                    browser::BrowserError::Launch("chrome exited".to_owned()),
                    "the browser did not start: chrome exited",
                ),
                (
                    browser::BrowserError::Timeout {
                        method: "Page.navigate",
                        timeout_ms: 10_000,
                    },
                    "Page.navigate did not answer within 10000 ms",
                ),
                (
                    browser::BrowserError::Protocol {
                        method: "Page.navigate",
                        message: "no target".to_owned(),
                    },
                    "Page.navigate failed: no target",
                ),
            ];
            for (error, expected_detail) in cases {
                let (status, code, detail) = panel_browser_error(error);
                assert_eq!(status, StatusCode::BAD_GATEWAY);
                assert_eq!(code, "browser_unavailable");
                assert_eq!(detail, expected_detail);
            }
        }

        #[test]
        fn panel_browser_api_filters_chrome_internal_targets_like_the_console() {
            let targets = vec![
                browser::TargetInfo {
                    id: "page-a".to_owned(),
                    title: "Example".to_owned(),
                    url: "https://example.com".to_owned(),
                    kind: "page".to_owned(),
                },
                browser::TargetInfo {
                    id: "newtab".to_owned(),
                    title: "New Tab".to_owned(),
                    url: "chrome://newtab/".to_owned(),
                    kind: "page".to_owned(),
                },
                browser::TargetInfo {
                    id: "untrusted".to_owned(),
                    title: "Omnibox".to_owned(),
                    url: "CHROME-UNTRUSTED://new-tab-page".to_owned(),
                    kind: "page".to_owned(),
                },
                browser::TargetInfo {
                    id: "devtools".to_owned(),
                    title: "DevTools".to_owned(),
                    url: "devtools://devtools/bundled/inspector.html".to_owned(),
                    kind: "page".to_owned(),
                },
                browser::TargetInfo {
                    id: "edge".to_owned(),
                    title: "Edge".to_owned(),
                    url: "edge://newtab/".to_owned(),
                    kind: "page".to_owned(),
                },
                browser::TargetInfo {
                    id: "blank".to_owned(),
                    title: "Blank".to_owned(),
                    url: "about:blank".to_owned(),
                    kind: "page".to_owned(),
                },
                browser::TargetInfo {
                    id: "worker".to_owned(),
                    title: "Worker".to_owned(),
                    url: "https://example.com/sw.js".to_owned(),
                    kind: "service_worker".to_owned(),
                },
                browser::TargetInfo {
                    id: "page-b".to_owned(),
                    title: "HTTP".to_owned(),
                    url: "http://example.net".to_owned(),
                    kind: "page".to_owned(),
                },
            ];

            assert_eq!(
                panel_browser_targets(&targets),
                vec![
                    json!({
                        "id": "page-a",
                        "title": "Example",
                        "url": "https://example.com",
                        "type": "page",
                    }),
                    json!({
                        "id": "page-b",
                        "title": "HTTP",
                        "url": "http://example.net",
                        "type": "page",
                    }),
                ]
            );
        }

        #[test]
        fn panel_browser_api_frame_json_names_the_requested_target() {
            let frame = browser::CastFrame {
                data: "aGVsbG8=".to_owned(),
                width: 640,
                height: 480,
                at_ms: 123,
            };
            assert_eq!(
                panel_browser_cast_json("target-a", &frame),
                json!({
                    "target": "target-a",
                    "data": "aGVsbG8=",
                    "bytes": 5,
                    "at_ms": 123,
                    "stream": true,
                })
            );

            let screenshot = browser::Screenshot {
                data: "iVBORw0KGgo=".to_owned(),
                bytes: 8,
            };
            assert_eq!(
                panel_browser_screenshot_json("target-b", &screenshot, 456),
                json!({
                    "target": "target-b",
                    "data": "iVBORw0KGgo=",
                    "bytes": 8,
                    "at_ms": 456,
                    "stream": false,
                })
            );
        }
    }

    // A missing case or a fixture served as placeholder HTML would hide a whole browser scenario.
    #[tokio::test]
    async fn device_ui_fixture_manifest_serves_current_renderers() {
        let fixture = fixture("device-ui-contract", Some(&token_hex()));
        let app = device_ui_fixture_app(
            fixture.app(),
            Arc::new(Mutex::new(json!({"panel":"/panel","activity":"/activity"}))),
            Arc::new(Mutex::new("f".repeat(64))),
        );
        let (status, manifest) = send(app.clone(), get("/__ui-fixtures/manifest", None)).await;
        assert_eq!(status, StatusCode::OK, "browser matrix manifest must exist");
        let cases = manifest["cases"].as_array().expect("named browser cases");
        assert_eq!(cases.len(), 22);
        for case in cases {
            let (status, html) =
                send_raw(app.clone(), get(case["url"].as_str().unwrap(), None)).await;
            assert_eq!(status, StatusCode::OK, "{}", case["name"]);
            assert!(html.contains("<!DOCTYPE html>"));
            assert!(html.contains("summrise-panel"));
            assert_eq!(
                html.matches("<h1").count(),
                1,
                "{} keeps an honest document title",
                case["name"]
            );
            assert!(html.contains(if case["kind"] == "panel" {
                "id=\"content\""
            } else {
                "id=\"main\""
            }));
            let marker = match case["name"].as_str().unwrap() {
                "panel-normal" => "https://console.example.test",
                "panel-first" => "id=\"enroll-form\"",
                "panel-empty" => "No call has been recorded on this machine yet.",
                "panel-unreadable" => "id=\"workspace-unreadable\"",
                "panel-bounded-long" => "The newest 200 lines; older lines are not shown.",
                "panel-workspace-working" => "Opened https://example.test/workspace",
                "panel-workspace-machine" => "Ran a command",
                "panel-workspace-empty" => "No call has been recorded on this machine yet.",
                "panel-workspace-browser" => "id=\"browser-frame\"",
                "panel-workspace-files" => "id=\"files-list\"",
                "panel-workspace-bounded-long" => "https://example.test/very-long-url-",
                "activity-working" => "data-state=\"working\"",
                "activity-refused" => "class=\"current-refusal\"",
                "activity-closed-failure" => "data-goal=\"unavailable\"",
                "activity-aborted" => "data-state=\"aborted\"",
                "activity-orphan" => "data-retained=\"false\"",
                "activity-no-goal" => "data-goal=\"none\"",
                "activity-no-session-empty" => "data-state=\"empty\"",
                "activity-no-session-recorded" => "data-state=\"rows\"",
                "activity-unreadable" => "data-state=\"unreadable\"",
                "activity-multi-long" => "session-fixture-second-distinguishable",
                "activity-missing-session" => "data-missing-session=\"session-fixture-missing\"",
                other => panic!("unexpected browser case {other}"),
            };
            assert!(
                html.contains(marker),
                "{} must render its named scenario",
                case["name"]
            );
            match case["name"].as_str().unwrap() {
                "panel-workspace-working" => {
                    assert!(html.contains("data-session=\"session-fixture-current\""));
                    assert!(html.contains("terminal.write"));
                    assert!(html.contains("browser.open"));
                    assert!(html.contains("id=\"follow-current\""));
                }
                "panel-workspace-machine" => {
                    assert!(html.contains("Unattributed work"));
                    assert!(html.contains("<h3>Showing: unattributed work</h3>"));
                    assert!(!html.contains("data-session=\"session-fixture-current\""));
                }
                "panel-workspace-empty" => {
                    assert!(html.contains("id=\"workspace-empty\""));
                    assert!(!html.contains("data-event-id="));
                }
                "panel-workspace-browser" => {
                    assert!(html.contains("id=\"browser-targets\""));
                    assert!(html.contains("id=\"browser-address\""));
                    assert!(html.contains("id=\"browser-frame\""));
                }
                "panel-workspace-files" => {
                    assert!(html.contains("data-view=\"files\""));
                    assert!(html.contains("id=\"files-breadcrumbs\""));
                    assert!(html.contains("id=\"files-status\""));
                    assert!(html.contains("id=\"files-retry\""));
                    assert!(!html.contains("available in a later stage"));
                }
                "panel-workspace-bounded-long" => {
                    assert!(html.contains("command=printf"));
                    assert!(html.contains("path=/tmp/directory"));
                }
                _ => {}
            }
        }
        assert_eq!(
            send_raw(fixture.app(), get("/__ui-fixtures/manifest", None))
                .await
                .0,
            StatusCode::NOT_FOUND,
            "fixture routes are opt-in test utilities, never production routes"
        );
    }

    const DEVICE_UI_CASES: &[(&str, &str)] = &[
        ("panel-normal", "panel"),
        ("panel-first", "panel"),
        ("panel-empty", "panel"),
        ("panel-unreadable", "panel"),
        ("panel-bounded-long", "panel"),
        ("panel-workspace-working", "panel"),
        ("panel-workspace-machine", "panel"),
        ("panel-workspace-empty", "panel"),
        ("panel-workspace-browser", "panel"),
        ("panel-workspace-files", "panel"),
        ("panel-workspace-bounded-long", "panel"),
        ("activity-working", "activity"),
        ("activity-refused", "activity"),
        ("activity-closed-failure", "activity"),
        ("activity-aborted", "activity"),
        ("activity-orphan", "activity"),
        ("activity-no-goal", "activity"),
        ("activity-no-session-empty", "activity"),
        ("activity-no-session-recorded", "activity"),
        ("activity-unreadable", "activity"),
        ("activity-multi-long", "activity"),
        ("activity-missing-session", "activity"),
    ];
    const UI_FIXTURE_NOW: u64 = 1_790_000_600_000;

    fn device_ui_session(id: &str) -> panel::SessionFacts {
        panel::SessionFacts {
            kind: "pty".into(),
            shell: "/bin/bash".into(),
            id: id.into(),
            holder: "fixture author".into(),
            goal: Some("Make the machine's work understandable 让设备工作清楚可见".into()),
            goal_by: Some("fixture author".into()),
            open_txn: Some("txn-fixture-current".into()),
            open_purpose: Some("Inspect the isolated workspace".into()),
            last_call: Some("files.read".into()),
            last_call_at_ms: Some(UI_FIXTURE_NOW - 1_000),
            alive: true,
        }
    }

    fn device_ui_txn(id: &str, state: &str) -> panel::TxnFact {
        panel::TxnFact {
            id: id.into(),
            purpose: "Inspect the isolated workspace and report observed results".into(),
            author: "fixture author".into(),
            session: Some("session-fixture-current".into()),
            work_session: None,
            state: state.into(),
            reason: (state == "aborted").then(|| "The attempt did not achieve its purpose".into()),
            started_at_ms: UI_FIXTURE_NOW - 60_000,
            ended_at_ms: (state != "working").then_some(UI_FIXTURE_NOW - 1_000),
            calls: 1,
            failures: 0,
            refusals: 0,
            duration_ms: 59_000,
            retained: true,
        }
    }

    fn device_ui_audit(txn: &str, failed: bool, refused: bool) -> Vec<Value> {
        vec![
            json!({"id":1,"ts_ms":UI_FIXTURE_NOW-2_000,"event":"begin","tool":"runs.exec",
                "decision":if refused {"deny"} else {"allow"},"transport":"loopback","txn":txn,
                "args":"fixture command; isolated temporary workspace"}),
            json!({"id":1,"ts_ms":UI_FIXTURE_NOW-1_000,"event":"end","ok":!failed,
                "error_kind":if refused {"no_grant"} else if failed {"tool_failed"} else {""},
                "transport":"loopback","txn":txn}),
        ]
    }

    // These are facts supplied to the production renderer, never simulated successful backends.
    fn device_ui_panel_case(name: &str) -> panel::PanelFacts {
        let data_dir = "/tmp/summrise-ui-fixture".to_owned();
        let (token_file, token_command) = panel::token_facts(&data_dir);
        let mut facts = panel::PanelFacts {
            version: "2.0.15".into(),
            channel: "canary".into(),
            sha256: "b".repeat(64),
            pid: 4242,
            data_dir,
            mcp_endpoint: "http://127.0.0.1:18080/mcp".into(),
            token_file,
            token_command,
            state: Some(
                json!({"schema":1,"update":{"phase":"idle","to":null,"outcome":null,"lastResultAtMs":null}}),
            ),
            events: Vec::new(),
            audit: Some(device_ui_audit("txn-fixture-current", false, false)),
            audit_truncated: false,
            console_attempt: None,
            console_url: Some("https://console.example.test".into()),
            sessions: vec![device_ui_session("session-fixture-current")],
            txns: vec![device_ui_txn("txn-fixture-current", "working")],
            panel_token: "f".repeat(64),
        };
        match name {
            "panel-workspace-working" => {
                facts.audit = Some(vec![
                    json!({"id":1,"ts_ms":UI_FIXTURE_NOW-2_000,"event":"begin","tool":"terminal.write",
                        "decision":"allow","transport":"loopback","txn":"txn-fixture-current",
                        "args":"session=session-fixture-current command=cargo test"}),
                    json!({"id":1,"ts_ms":UI_FIXTURE_NOW-1_500,"event":"end","ok":true,
                        "outcome":"characters written","transport":"loopback","txn":"txn-fixture-current"}),
                    json!({"id":2,"ts_ms":UI_FIXTURE_NOW-1_000,"event":"begin","tool":"browser.open",
                        "decision":"allow","transport":"loopback","txn":"txn-fixture-current",
                        "args":"url=https://example.test/workspace"}),
                    json!({"id":2,"ts_ms":UI_FIXTURE_NOW-500,"event":"end","ok":true,
                        "outcome":"opened","transport":"loopback","txn":"txn-fixture-current"}),
                ]);
            }
            "panel-workspace-machine" => {
                facts.sessions.clear();
                facts.txns.clear();
                facts.audit = Some(vec![
                    json!({"id":3,"ts_ms":UI_FIXTURE_NOW-2_000,"event":"begin","tool":"runs.exec",
                        "decision":"allow","transport":"loopback","args":"command=cargo test --manifest-path device/Cargo.toml"}),
                    json!({"id":3,"ts_ms":UI_FIXTURE_NOW-1_000,"event":"end","ok":true,
                        "outcome":"exit status 0","transport":"loopback"}),
                ]);
            }
            "panel-workspace-empty" => {
                facts.sessions.clear();
                facts.txns.clear();
                facts.audit = Some(Vec::new());
            }
            "panel-workspace-browser" => {
                facts.sessions.clear();
                facts.txns.clear();
                facts.audit = Some(vec![
                    json!({"id":4,"ts_ms":UI_FIXTURE_NOW-2_000,"event":"begin","tool":"terminal.write",
                        "decision":"allow","transport":"loopback","args":"command=inspect-workspace"}),
                    json!({"id":4,"ts_ms":UI_FIXTURE_NOW-1_500,"event":"end","ok":true,
                        "outcome":"characters written","transport":"loopback"}),
                    json!({"id":5,"ts_ms":UI_FIXTURE_NOW-1_000,"event":"begin","tool":"browser.navigate",
                        "decision":"allow","transport":"loopback","args":"url=https://example.test/browser"}),
                    json!({"id":5,"ts_ms":UI_FIXTURE_NOW-500,"event":"end","ok":true,
                        "outcome":"loaded","transport":"loopback"}),
                ]);
            }
            "panel-workspace-bounded-long" => {
                let url = format!(
                    "https://example.test/very-long-url-{}",
                    "segment".repeat(28)
                );
                let command = format!("printf '%s' '{}'", "command".repeat(30));
                let path = format!("/tmp/{}/notes.txt", "directory".repeat(25));
                facts.sessions[0].shell = path.clone();
                facts.audit = Some(vec![
                    json!({"id":6,"ts_ms":UI_FIXTURE_NOW-3_000,"event":"begin","tool":"terminal.write",
                        "decision":"allow","transport":"loopback","txn":"txn-fixture-current","args":format!("command={command}")}),
                    json!({"id":6,"ts_ms":UI_FIXTURE_NOW-2_500,"event":"end","ok":true,
                        "outcome":"characters written","transport":"loopback","txn":"txn-fixture-current"}),
                    json!({"id":7,"ts_ms":UI_FIXTURE_NOW-2_000,"event":"begin","tool":"browser.open",
                        "decision":"allow","transport":"loopback","txn":"txn-fixture-current","args":format!("url={url}")}),
                    json!({"id":7,"ts_ms":UI_FIXTURE_NOW-1_500,"event":"end","ok":true,
                        "outcome":"opened","transport":"loopback","txn":"txn-fixture-current"}),
                    json!({"id":8,"ts_ms":UI_FIXTURE_NOW-1_000,"event":"begin","tool":"files.write",
                        "decision":"allow","transport":"loopback","txn":"txn-fixture-current","args":format!("path={path}")}),
                    json!({"id":8,"ts_ms":UI_FIXTURE_NOW-500,"event":"end","ok":true,
                        "outcome":"bytes written","transport":"loopback","txn":"txn-fixture-current"}),
                ]);
            }
            "panel-first" => {
                facts.console_url = None;
                facts.sessions.clear();
                facts.txns.clear();
                facts.audit = Some(Vec::new());
            }
            "panel-empty" => {
                facts.sessions.clear();
                facts.txns.clear();
                facts.audit = Some(Vec::new());
            }
            "panel-unreadable" => {
                facts.state = None;
                facts.audit = None;
                facts.sessions.clear();
                facts.txns.clear();
            }
            "panel-bounded-long" => {
                let long = "VeryLongWorkspaceSegment超长工作目录".repeat(12);
                facts.data_dir = format!("/tmp/{long}/summrise");
                (facts.token_file, facts.token_command) = panel::token_facts(&facts.data_dir);
                facts.console_url = Some(format!("https://console.example.test/{long}"));
                facts.sessions[0].goal = Some(long.clone());
                facts.sessions[0].holder = long.clone();
                facts.sessions[0].shell = format!("/tmp/{long}/shell");
                facts.txns[0].purpose = long;
                facts.txns[0].calls = 100;
                facts.txns[0].failures = 8;
                facts.audit = Some(
                    (0..100u64)
                        .flat_map(|id| {
                            let mut pair =
                                device_ui_audit("txn-fixture-current", id % 13 == 0, false);
                            for row in &mut pair {
                                row["id"] = json!(id);
                                row["ts_ms"] = json!(UI_FIXTURE_NOW - 200_000 + id * 1_000);
                            }
                            pair
                        })
                        .collect(),
                );
                facts.audit_truncated = true;
            }
            _ => {}
        }
        facts.events = facts
            .audit
            .as_ref()
            .map(|rows| rows.iter().rev().take(EVENT_TAIL).cloned().collect())
            .unwrap_or_default();
        facts
    }

    fn device_ui_activity_case(name: &str) -> activity::ActivityFacts {
        let txn = "txn-fixture-current";
        let mut facts = activity::ActivityFacts {
            audit: Some(device_ui_audit(txn, false, false)),
            truncated: false,
            now_ms: UI_FIXTURE_NOW,
            boot: 1,
            panel_token: "f".repeat(64),
            txns: vec![device_ui_txn(txn, "working")],
            sessions: vec![device_ui_session("session-fixture-current")],
            selected_txn: Some(txn.into()),
            selected_session: Some("session-fixture-current".into()),
            host: "isolated UI fixture".into(),
            version: "2.0.15".into(),
            channel: "canary".into(),
        };
        match name {
            "activity-refused" => {
                facts.audit = Some(device_ui_audit(txn, true, true));
                facts.txns[0].calls = 0;
                facts.txns[0].refusals = 1;
            }
            "activity-closed-failure" => {
                facts.audit = Some(device_ui_audit(txn, true, false));
                facts.txns[0] = device_ui_txn(txn, "committed");
                facts.txns[0].failures = 1;
                facts.sessions.clear();
            }
            "activity-aborted" => {
                facts.txns[0] = device_ui_txn(txn, "aborted");
            }
            "activity-orphan" => {
                // The HTTP fact reader retains the audit's transaction id after its registry
                // receipt is gone; the renderer does not derive this fact itself.
                facts.txns = vec![panel::TxnFact {
                    id: txn.into(),
                    state: "unknown".into(),
                    started_at_ms: UI_FIXTURE_NOW - 60_000,
                    retained: false,
                    ..panel::TxnFact::default()
                }];
                facts.sessions.clear();
                facts.selected_session = None;
            }
            "activity-no-goal" => {
                facts.sessions[0].goal = None;
                facts.sessions[0].goal_by = None;
            }
            "activity-no-session-empty"
            | "activity-no-session-recorded"
            | "activity-unreadable" => {
                facts.txns.clear();
                facts.sessions.clear();
                facts.selected_session = None;
                facts.selected_txn = None;
                facts.audit = match name {
                    "activity-unreadable" => None,
                    "activity-no-session-empty" => Some(Vec::new()),
                    _ => Some(vec![
                        json!({"id":7,"event":"begin","ts_ms":UI_FIXTURE_NOW-1_000,"tool":"host.facts","decision":"allow","transport":"loopback"}),
                        json!({"id":7,"event":"end","ts_ms":UI_FIXTURE_NOW,"ok":true}),
                    ]),
                };
            }
            "activity-multi-long" => {
                let long =
                    "InspectLongWorkspaceAndExplainObservedResults检查超长工作目录与实际结果"
                        .repeat(10);
                facts.sessions[0].goal = Some(long.clone());
                facts.sessions[0].holder = long.clone();
                facts.txns[0].purpose = long;
                let mut second = device_ui_session("session-fixture-second-distinguishable");
                second.goal = Some("Review the other session's goal 审阅另一会话".into());
                second.open_txn = None;
                second.open_purpose = None;
                facts.sessions.push(second);
                let mut old = device_ui_txn("txn-fixture-earlier", "committed");
                old.failures = 1;
                old.started_at_ms -= 120_000;
                facts.txns.push(old);
                facts.audit.as_mut().unwrap().extend(
                    device_ui_audit("txn-fixture-earlier", true, false)
                        .into_iter()
                        .map(|mut row| {
                            row["id"] = json!(2);
                            row
                        }),
                );
            }
            "activity-missing-session" => {
                // An explicit `?session=` the record does not name selects nothing
                // (`select_session` returns None for an unknown explicit id), so the page states
                // the missing session as its title while the known session stays in the rail.
                facts.selected_session = Some("session-fixture-missing".into());
            }
            _ => {}
        }
        facts
    }

    fn device_ui_fixture_app(
        app: Router,
        live: Arc<Mutex<Value>>,
        panel_token: Arc<Mutex<String>>,
    ) -> Router {
        let manifest = axum::routing::get(move || {
            let live = live.lock().expect("fixture manifest").clone();
            async move {
                let cases: Vec<Value> = DEVICE_UI_CASES
                    .iter()
                    .map(|(name, kind)| {
                        let mut item = json!({
                            "name": name,
                            "url": format!("/__ui-fixtures/{name}"),
                            "kind": kind,
                            "expectedH1Count": 1,
                        });
                        if *name == "panel-workspace-files" {
                            item["view"] = json!("files");
                        }
                        item
                    })
                    .collect();
                Json(json!({"cases": cases, "live": live}))
            }
        });
        let page_token = panel_token.clone();
        app.route("/__ui-fixtures/manifest", manifest).route(
            "/__ui-fixtures/:name",
            axum::routing::get(
                move |axum::extract::Path(name): axum::extract::Path<String>| {
                    let token = page_token.lock().expect("fixture page token").clone();
                    device_ui_fixture_page(name, token)
                },
            ),
        )
    }

    async fn device_ui_fixture_page(name: String, panel_token: String) -> Response {
        let Some((_, kind)) = DEVICE_UI_CASES.iter().find(|(case, _)| *case == name) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let html = if *kind == "panel" {
            let mut facts = device_ui_panel_case(&name);
            if name == "panel-workspace-files" {
                // This fixture exercises the real Files endpoint, so its page must carry the same
                // boot token as the router rather than the synthetic token used by frozen fixtures.
                facts.panel_token = panel_token;
            }
            let requested = match name.as_str() {
                "panel-workspace-working" => Some("session-fixture-current"),
                "panel-workspace-machine" | "panel-workspace-browser" | "panel-workspace-files" => {
                    Some("machine")
                }
                _ => None,
            };
            // The flat panel resolves its first-class view from ?view=. Fixtures that exercise a
            // workspace must render that view, not the Overview default, or their controls stay
            // hidden and the semantic capture is structurally wrong.
            let view = match name.as_str() {
                "panel-empty"
                | "panel-first"
                | "panel-unreadable"
                | "panel-workspace-empty"
                | "panel-workspace-machine" => Some("work"),
                "panel-workspace-working"
                | "panel-workspace-browser"
                | "panel-workspace-files"
                | "panel-workspace-bounded-long" => Some("live"),
                _ => None,
            };
            panel::page_with_view(&facts, requested, view, "acceptance-boot")
        } else {
            activity::page(&device_ui_activity_case(&name))
        };
        Html(html.into_string()).into_response()
    }

    /// Abort only the temporary listener this test created, including on a failed assertion.
    struct DeviceUiServer(PanelServer);

    impl Drop for DeviceUiServer {
        fn drop(&mut self) {
            self.0._handle.abort();
        }
    }

    async fn device_ui_close_sessions(server: &PanelServer, panel_token: &str) {
        let http = client();
        let response = http
            .get(format!("{}/api/terminal", server.base_url))
            .header(PANEL_TOKEN_HEADER, panel_token)
            .send()
            .await
            .expect("fixture session list");
        let sessions: Value =
            serde_json::from_str(&response.text().await.expect("fixture sessions text"))
                .expect("fixture sessions JSON");
        for session in sessions["sessions"].as_array().expect("fixture sessions") {
            let id = session["id"].as_str().expect("fixture session id");
            let closed = http
                .post(format!("{}/api/terminal/{id}/close", server.base_url))
                .header(PANEL_TOKEN_HEADER, panel_token)
                .send()
                .await
                .expect("temporary session closes");
            assert_eq!(
                closed.status(),
                StatusCode::OK,
                "only an owned fixture session is closed"
            );
        }
    }

    struct DeviceUiSeedTask(tokio::task::JoinHandle<Value>);

    impl Drop for DeviceUiSeedTask {
        fn drop(&mut self) {
            self.0.abort();
        }
    }

    async fn device_ui_seed_task<F>(
        server: &PanelServer,
        panel_token: &str,
        seed: F,
    ) -> Result<Value, tokio::task::JoinError>
    where
        F: std::future::Future<Output = Value> + Send + 'static,
    {
        let mut task = DeviceUiSeedTask(tokio::spawn(seed));
        let result = (&mut task.0).await;
        if result.is_err() {
            // Keep the owned listener alive until all partially seeded sessions have closed.
            device_ui_close_sessions(server, panel_token).await;
        }
        result
    }

    #[tokio::test]
    async fn device_ui_seed_failure_closes_its_owned_sessions() {
        let install_token = mint_panel_token();
        let fixture = fixture("device-ui-seed-failure", Some(&install_token));
        let server = DeviceUiServer(PanelServer::start(fixture.app()).await);
        let http = client();
        let panel_token = served_token(&http, &server.0).await;
        let base_url = server.0.base_url.clone();
        let failed = device_ui_seed_task(&server.0, &panel_token, async move {
            let mut mcp = McpClient::start(&base_url, &install_token).await;
            mcp.call("terminal.create", json!({"kind":"pty"})).await;
            panic!("controlled owned browser-seed preparation failure");
        })
        .await;
        let response = http
            .get(format!("{}/api/terminal", server.0.base_url))
            .header(PANEL_TOKEN_HEADER, &panel_token)
            .send()
            .await
            .expect("the device answers");
        let text = response.text().await.expect("the answer is text");
        let after_failure: Value = serde_json::from_str(&text).unwrap();
        device_ui_close_sessions(&server.0, &panel_token).await;
        assert!(failed.unwrap_err().is_panic());
        assert_eq!(
            after_failure["sessions"],
            json!([]),
            "failed preparation must close its actual temporary sessions before returning"
        );
    }

    async fn device_ui_seed(server: &PanelServer, install_token: &str) -> Value {
        let panel_token = served_token(&client(), server).await;
        let base_url = server.base_url.clone();
        let install_token = install_token.to_owned();
        match device_ui_seed_task(server, &panel_token, async move {
            device_ui_seed_calls(&base_url, &install_token).await
        })
        .await
        {
            Ok(seed) => seed,
            Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
            Err(error) => panic!("owned browser seed task failed: {error}"),
        }
    }

    async fn device_ui_seed_calls(base_url: &str, install_token: &str) -> Value {
        let mut mcp = McpClient::start(base_url, install_token).await;
        let mut session_ids = Vec::new();
        let mut txn_ids = Vec::new();
        for (index, goal) in [
            "Inspect the isolated browser workspace",
            "Review the second session's observations",
        ]
        .iter()
        .enumerate()
        {
            let created = mcp
                .call("terminal.create", json!({"kind":"pty","goal":goal}))
                .await;
            let id = created["id"]
                .as_str()
                .expect("actual temporary session")
                .to_owned();
            let begun = mcp.call("txn.begin", json!({"session":id,"purpose":format!("Prepare browser acceptance session {}",index+1)})).await;
            let txn = begun["txn"]
                .as_str()
                .expect("actual retained transaction")
                .to_owned();
            // The install door names the terminal session explicitly for session-bound work.
            mcp.call("terminal.read", json!({"id":id,"cursor":0,"txn":txn}))
                .await;
            if index == 0 {
                let receipt = mcp.call("txn.commit", json!({"txn":txn})).await;
                assert_eq!(receipt["state"], "committed");
            }
            session_ids.push(id);
            txn_ids.push(txn);
        }
        // A machine call from the install door requires its own device-scope transaction.
        let begun = mcp
            .call(
                "txn.begin",
                json!({"purpose":"Prepare the browser's actual machine-run detail"}),
            )
            .await;
        let run_txn = begun["txn"]
            .as_str()
            .expect("actual device-scope transaction")
            .to_owned();
        let run = mcp
            .call(
                "runs.exec",
                json!({"command":"echo SUMMRISE_UI_SEEDED_RUN","shell":true,"txn":run_txn}),
            )
            .await;
        let run_id = run["id"].as_str().expect("actual local run id").to_owned();
        let receipt = mcp.call("txn.commit", json!({"txn":run_txn})).await;
        assert_eq!(receipt["state"], "committed");
        json!({
            "panel":"/panel","root":"/","activity":"/activity",
            "sessionIds":session_ids,"txnIds":txn_ids,"runId":run_id,"runTxnId":run_txn,
            "receipt":format!("/activity?session={}&txn={}",session_ids[0],txn_ids[0]),
            "invalidSerialPort":"/__ui-fixtures/invalid-serial-port",
            "enrollConsoleUrl":"not-a-url","enrollCode":"e".repeat(64),
            "ptyMarker":format!("SUMMRISE_UI_{}", &mint_panel_token()[..16]),
            "controlledFailures":"CDP response interception only; no serial hardware or remote console"
        })
    }

    #[tokio::test]
    async fn device_ui_browser_seed_preserves_real_transaction_scopes() {
        let install_token = mint_panel_token();
        let fixture = fixture("device-ui-seed-scopes", Some(&install_token));
        fixture.saved_state();
        let (app, txns) = fixture.app_and_txns();
        let server = DeviceUiServer(PanelServer::start(app).await);
        let http = client();
        let panel_token = served_token(&http, &server.0).await;
        let seed = device_ui_seed(&server.0, &install_token).await;
        let response = http
            .get(format!("{}/api/terminal", server.0.base_url))
            .header(PANEL_TOKEN_HEADER, &panel_token)
            .send()
            .await
            .expect("the device answers");
        let text = response.text().await.expect("the answer is text");
        let sessions: Value = serde_json::from_str(&text).expect("actual seeded session list");
        let ids = seed["sessionIds"].as_array().expect("two seeded sessions");
        let txn_ids = seed["txnIds"]
            .as_array()
            .expect("two session-bound records");
        assert_eq!(ids.len(), 2);
        assert_eq!(txn_ids.len(), 2);
        let records: Vec<_> = txn_ids
            .iter()
            .map(|id| {
                txns.get(&TxnId::new(id.as_str().unwrap()))
                    .expect("actual session record")
            })
            .collect();
        let run_txn = txns
            .get(&TxnId::new(
                seed["runTxnId"]
                    .as_str()
                    .expect("actual machine run transaction"),
            ))
            .expect("retained machine receipt");
        let run = http
            .get(format!(
                "{}/api/runs/{}",
                server.0.base_url,
                seed["runId"].as_str().expect("actual run id")
            ))
            .header(PANEL_TOKEN_HEADER, &panel_token)
            .send()
            .await
            .expect("actual run detail");
        let run_status = run.status();
        let run: Value = serde_json::from_str(&run.text().await.unwrap()).unwrap();
        let audit: Vec<Value> = fs::read_to_string(fixture.config.data.join("events.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let (activity_status, _activity) = get_text(
            &http,
            &format!(
                "{}/activity?session={}",
                server.0.base_url,
                ids[0].as_str().unwrap()
            ),
        )
        .await;
        device_ui_close_sessions(&server.0, &panel_token).await;
        for (index, goal) in [
            "Inspect the isolated browser workspace",
            "Review the second session's observations",
        ]
        .iter()
        .enumerate()
        {
            let id = ids[index].as_str().unwrap();
            let session = sessions["sessions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["id"] == id)
                .expect("actual live seeded session");
            assert_eq!(session["goal"]["text"], *goal);
            assert_eq!(records[index].session().map(SessionRef::as_str), Some(id));
            assert_eq!(records[index].goal_at_start().map(Goal::text), Some(*goal));
            assert_eq!(
                records[index].state(),
                if index == 0 {
                    TxnState::Committed
                } else {
                    TxnState::Working
                }
            );
            assert_eq!(
                (
                    records[index].calls(),
                    records[index].failures(),
                    records[index].refusals()
                ),
                (1, 0, 0)
            );
        }
        assert!(run_txn.is_device_scope());
        assert_eq!(run_txn.state(), TxnState::Committed);
        assert_eq!(
            (run_txn.calls(), run_txn.failures(), run_txn.refusals()),
            (1, 0, 0)
        );
        assert_eq!(run_status, StatusCode::OK);
        assert_eq!(run["run"]["id"], seed["runId"]);
        assert_eq!(activity_status, StatusCode::OK);
        // The Overview IA bounds the feed to the newest window; the machine run's own retained
        // record is the authority that the old global disclosure used to reflect.
        assert_eq!(
            run_txn.purpose(),
            "Prepare the browser's actual machine-run detail",
            "the machine run keeps its device-scope claim"
        );
        assert!(audit.iter().any(|row| row["event"] == "begin"
            && row["tool"] == "runs.exec"
            && row["txn"] == seed["runTxnId"]));
        assert!(
            audit.len() < panel::TIMELINE_LINES,
            "the actual run stays in the global browser feed window"
        );
        assert_eq!(
            seed["receipt"],
            format!(
                "/activity?session={}&txn={}",
                ids[0].as_str().unwrap(),
                txn_ids[0].as_str().unwrap()
            )
        );
    }

    // This gate catches backend/view drift: its browser must type into a real PTY, navigate actual
    // session/receipt queries and exercise the existing protected panel forms. Failure fixtures are
    // separately named in the manifest and must never be reported as remote operator successes.
    #[tokio::test]
    #[ignore = "browser runtime required; CI invokes device_ui_browser_acceptance"]
    async fn device_ui_browser_acceptance() {
        let install_token = mint_panel_token();
        let fixture = fixture("device-ui-browser", Some(&install_token));
        fixture.saved_state();
        let files_root = fixture.config.files_root.clone();
        fs::create_dir_all(files_root.join("docs/nested")).expect("Files fixture directories");
        fs::create_dir_all(files_root.join("empty")).expect("Files empty fixture directory");
        fs::write(files_root.join("README.md"), b"fixture notes\n")
            .expect("Files fixture root file");
        fs::write(files_root.join("docs/guide.md"), b"nested guide\n")
            .expect("Files fixture nested file");
        for index in 0..40 {
            fs::write(
                files_root
                    .join("docs/nested")
                    .join(format!("note-{index:02}.txt")),
                b"nested fixture\n",
            )
            .expect("Files fixture long-list file");
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink("private-symlink-target", files_root.join("workspace-link"))
            .expect("Files fixture other entry");
        let live = Arc::new(Mutex::new(
            json!({"panel":"/panel","root":"/","activity":"/activity"}),
        ));
        let chrome = std::env::var_os("CHROME")
            .into_iter()
            .chain(
                [
                    "google-chrome",
                    "google-chrome-stable",
                    "chromium",
                    "chromium-browser",
                ]
                .map(std::ffi::OsString::from),
            )
            .find(|candidate| {
                std::process::Command::new(candidate)
                    .arg("--version")
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .is_ok_and(|status| status.success())
            })
            .map(PathBuf::from)
            .expect("the real-browser gate needs an installed headless Chromium");
        let chrome_env = chrome.clone();
        let browser = Arc::new(browser::BrowserRegistry::with_chrome(
            &fixture.config.data,
            chrome,
        ));
        let (app, routed_browser, _txns, _runs) =
            fixture.app_and_txns_with_browser(Arc::clone(&browser));
        assert!(
            Arc::ptr_eq(&browser, &routed_browser),
            "the acceptance router must retain the exact headless-only fixture registry"
        );
        let fixture_panel_token = Arc::new(Mutex::new(String::new()));
        let server = DeviceUiServer(
            PanelServer::start(device_ui_fixture_app(
                app,
                Arc::clone(&live),
                Arc::clone(&fixture_panel_token),
            ))
            .await,
        );
        let http = client();
        let panel_token = served_token(&http, &server.0).await;
        *fixture_panel_token
            .lock()
            .expect("fixture page token handoff") = panel_token.clone();
        let seed = device_ui_seed(&server.0, &install_token).await;
        *live.lock().expect("browser live handoff") = seed;

        // Verify security on the actual router before the browser touches any controls.
        for path in ["/api/terminal/create", "/api/panel/update", "/panel/enroll"] {
            let request = http.post(format!("{}{path}", server.0.base_url));
            let response = if path == "/api/terminal/create" {
                request
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(json!({"kind":"pty"}).to_string())
                    .send()
                    .await
            } else {
                request.form(&[("panel_token", "")]).send().await
            }
            .expect("token refusal answers");
            assert_eq!(
                response.status(),
                StatusCode::FORBIDDEN,
                "protected action {path}"
            );
        }
        let response = http
            .get(format!("{}/api/activity", server.0.base_url))
            .send()
            .await
            .expect("activity refuses missing token");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        let out = std::env::var_os("SUMMRISE_DEVICE_UI_OUT")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::var_os("CARGO_TARGET_DIR")
                    .map(PathBuf::from)
                    .unwrap_or_else(std::env::temp_dir)
                    .join("device-ui-browser-acceptance")
            });
        fs::create_dir_all(&out).expect("owned browser evidence directory");
        let script =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/device-ui-browser.mjs");
        let result = tokio::time::timeout(
            Duration::from_secs(480),
            tokio::process::Command::new("node")
                .arg(script)
                .arg("--base-url")
                .arg(&server.0.base_url)
                .arg("--out")
                .arg(&out)
                // ONE browser for both halves of the gate. The registry above and the Node
                // driver each used to resolve their own Chromium from CHROME/PATH; a step that
                // changes PATH can give them different binaries, and the cast interaction then
                // compares frames from one browser while driving another.
                .env("CHROME", &chrome_env)
                .kill_on_drop(true)
                .output(),
        )
        .await;

        // Close only this fixture's sessions, even when the browser reports a failure.
        device_ui_close_sessions(&server.0, &panel_token).await;
        let result = result
            .expect("device UI browser gate exceeded eight minutes")
            .expect("Node must be installed for the browser gate");
        fs::write(out.join("driver.stdout.log"), &result.stdout).expect("driver stdout evidence");
        fs::write(out.join("driver.stderr.log"), &result.stderr).expect("driver stderr evidence");
        fs::write(
            out.join("driver.exit"),
            format!("{}\n", result.status.code().unwrap_or(-1)),
        )
        .expect("driver exit evidence");
        assert!(
            result.status.success(),
            "device UI browser gate failed ({:?}); evidence: {}",
            result.status.code(),
            out.display()
        );
        println!("Device UI browser evidence: {}", out.display());
    }

    fn get(uri: &str, bearer: Option<&str>) -> Request<Body> {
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

    async fn send(app: Router, request: Request<Body>) -> (StatusCode, Value) {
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
    async fn send_raw(app: Router, request: Request<Body>) -> (StatusCode, String) {
        let response = app.oneshot(request).await.expect("the router answers");
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("the body is readable");
        (status, String::from_utf8_lossy(&bytes).into_owned())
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
    fn device_console_page_opens_only_on_the_literal_1() {
        assert!(device_console_page_enabled_for(Some("1")));
        for value in [
            None,
            Some(""),
            Some("0"),
            Some("off"),
            Some("ON"),
            Some("true"),
            Some(" 1"),
            Some("1 "),
            Some("10"),
        ] {
            assert!(
                !device_console_page_enabled_for(value),
                "{value:?} must keep the flag-off route table"
            );
        }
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

    /// **C1: THE LOOPBACK SURFACE SERVES THE CONSOLE PAGE ONLY WHEN THE FLAG IS ON.** With
    /// `SUMMRISE_DEVICE_CONSOLE_PAGE=1` the router built in this test mounts the console-page
    /// static router at `/console-app`: the bare prefix and `/app` answer the stamped page, the
    /// trailing slash redirects to the bare prefix (axum's nest matches the bare prefix for the
    /// inner `/`), and there is no `/events` (the static router owns no page source). With the
    /// flag unset the same paths are 404 and no page is constructed.
    ///
    /// The stamped value is this fixture's release version, except that the stamp is a
    /// process-wide one-time claim (`summrise-console-page`'s `PAGE_VERSION`): in a full-suite
    /// run an entry-door fixture that built a `StaticPage` first has already stamped its empty
    /// version, and a later construction is a no-op by that crate's contract. A run filtered to
    /// this test stamps exactly the fixture version asserted below.
    #[tokio::test]
    async fn the_console_page_mounts_at_console_app_only_when_the_flag_is_on() {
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
            !body.contains("summrise-panel"),
            "the static page carries no panel token"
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

        std::env::remove_var("SUMMRISE_DEVICE_CONSOLE_PAGE");
        let app_off = fixture.app();
        for path in ["/console-app", "/console-app/app"] {
            let (status, _, _) = get_path(app_off.clone(), path).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "flag off: GET {path}");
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
        crate::ensure_state(&fixture.store, true, 1_794_045_000_000)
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
        crate::ensure_state(&fixture.store, true, 1_794_045_000_000)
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
        crate::ensure_state(&fixture.store, true, 1_794_045_000_000)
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

    /// The panel token the served page carries, extracted the way the page's own script reads it.
    fn panel_meta(content: &str) -> Option<String> {
        const OPEN: &str = r#"<meta name="summrise-panel" content=""#;
        let start = content.find(OPEN)? + OPEN.len();
        let rest = &content[start..];
        let end = rest.find('"')?;

        Some(rest[..end].to_owned())
    }

    async fn served_token(client: &reqwest::Client, server: &PanelServer) -> String {
        let (status, html) = get_text(client, &server.base_url).await;
        assert_eq!(status, StatusCode::OK);

        panel_meta(&html).expect("the panel carries this boot's token in its meta tag")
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

    #[tokio::test]
    async fn the_panel_page_carries_a_fresh_token_and_the_enroll_form() {
        let fixture = fixture("panel-page", None);
        let client = client();
        // Two separately built routers: each one mints its own boot token.
        let first = PanelServer::start(fixture.app()).await;
        let second = PanelServer::start(fixture.app()).await;

        let (status, html) = get_text(&client, &first.base_url).await;
        assert_eq!(status, StatusCode::OK);
        let token = panel_meta(&html).expect("GET / carries the panel token meta tag");
        assert_eq!(token.len(), 64, "the token is 32 bytes as hex: {token}");
        assert!(
            token
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
            "the token is lowercase hex: {token}"
        );
        // The form is a plain POST now: the page carries the token in a hidden field because a form
        // cannot set `x-summrise-panel`, and the answer is a redirect with the outcome.
        assert!(
            html.contains("action=\"/panel/enroll\""),
            "the enroll form posts to the panel's own route"
        );
        assert!(
            html.contains("name=\"panel_token\""),
            "the form carries this boot's token in a field"
        );
        for id in [
            "enroll-console",
            "enroll-code",
            "enroll-force",
            "enroll-plaintext",
            "enroll-submit",
            "enroll-status",
            "local-endpoint",
            "local-token-file",
            "local-token-command",
            "local-config",
            "copy-local",
            "local-copy-status",
        ] {
            assert!(
                html.contains(&format!("id=\"{id}\"")),
                "the form carries #{id}: {html}"
            );
        }
        assert!(
            html.contains(r#"role="status""#),
            "the status line is announced to a screen reader"
        );
        assert!(
            html.contains(r#"src="/panel/panel-workspace.js""#),
            "the Overview IA loads one workspace asset; the page no longer carries the terminal glue"
        );
        assert!(
            html.contains("Connect a client"),
            "the panel explains the local MCP path"
        );
        assert!(
            html.contains("Copy local MCP config"),
            "the local config is copyable"
        );
        assert!(
            !html.contains("__PANEL_TOKEN__"),
            "the served page carries the token, not the placeholder"
        );

        let (other_status, other_html) = get_text(&client, &second.base_url).await;
        assert_eq!(other_status, StatusCode::OK);
        let other = panel_meta(&other_html).expect("the second server carries its own token");
        assert_ne!(token, other, "a second boot gets a second token");
    }

    #[tokio::test]
    async fn the_panel_lists_the_live_terminal_sessions() {
        let fixture = fixture("panel-terminal", None);
        let client = client();
        let server = PanelServer::start(fixture.app()).await;

        let (status, html) = get_text(&client, &server.base_url).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            html.contains("id=\"terminal-sessions\""),
            "the panel's terminal card carries the live list"
        );

        let panel_token = served_token(&client, &server).await;
        let response = client
            .get(format!("{}/api/terminal", server.base_url))
            .header(PANEL_TOKEN_HEADER, &panel_token)
            .send()
            .await
            .expect("the device answers");
        let status = response.status();
        let body = response.text().await.expect("the answer is text");
        assert_eq!(status, StatusCode::OK);
        let list: serde_json::Value =
            serde_json::from_str(&body).expect("the terminal list is JSON");
        assert_eq!(list["sessions"], serde_json::json!([]));
    }

    /// The workspace keeps an orphan transaction id as evidence without inventing a receipt.
    #[tokio::test]
    async fn the_panel_workspace_keeps_an_orphan_transaction_without_a_receipt() {
        let fixture = fixture("panel-orphan-receipt", None);
        write_audit(&fixture, &orphan_audit());
        let client = client();
        let server = PanelServer::start(fixture.app()).await;

        let (status, html) = get_text(&client, &format!("{}/panel", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            html.contains("data-txn=\"txn-gone\""),
            "the workspace keeps the orphan transaction id as evidence: {html}"
        );
        assert!(
            !html.contains("0 calls · 0 failures · 0 refused"),
            "the unretained fact's zero counters are not printed as a receipt: {html}"
        );
    }

    /// The ledger is built from the same facts: an orphan keeps the claim its `txn.begin` row
    /// carries in this tail, while its receipt (counts and declared ending) is not retained.
    #[tokio::test]
    async fn the_activity_ledger_shows_an_orphans_claim_but_not_its_receipt() {
        let fixture = fixture("activity-orphan-purpose", None);
        write_audit(&fixture, &orphan_audit());
        let client = client();
        let server = PanelServer::start(fixture.app()).await;

        let (status, html) = get_text(&client, &format!("{}/activity", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);
        // The Overview IA paints one workspace event list: an orphan keeps the transaction id the
        // audit carried, its claim is the begin row's own argument, and no receipt ending is invented.
        let start = html
            .find(r#"<ol class="workspace-event-list""#)
            .expect("the workspace event list is drawn");
        let end = html[start..].find("</ol>").expect("the event list closes");
        let events = &html[start..start + end];

        assert!(
            events.contains(r#"data-txn="txn-gone""#),
            "the orphan's transaction id survives as evidence: {events}"
        );
        assert!(
            events.contains("purpose=fix the parser"),
            "the claim comes from the audit's own begin row: {events}"
        );
        assert!(
            !events.contains("Committed.") && !events.contains("Aborted."),
            "a missing receipt declares no ending: {events}"
        );
        assert!(
            events.contains(r#"data-group="other""#) && !events.contains(r#"data-group="machine""#),
            "an orphan's scope is unknown, so no machine group is guessed: {events}"
        );
    }

    /// When the `txn.begin` row has left the bounded tail, nothing here can report the claim: the
    /// ledger says the purpose is not retained, and still invents no receipt.
    #[tokio::test]
    async fn an_orphan_whose_begin_left_the_tail_says_its_purpose_is_not_retained() {
        let fixture = fixture("activity-orphan-begin-gone", None);
        let at = 1_761_566_400_000u64;
        // The id arrives on a call row; its `txn.begin` row is older than this tail.
        write_audit(
            &fixture,
            &[
                json!({
                    "id": 2, "ts_ms": at + 1_000, "event": "begin", "tool": "files.read",
                    "decision": "allow", "transport": "panel", "txn": "txn-gone"
                }),
                json!({
                    "id": 2, "ts_ms": at + 1_100, "event": "end", "ok": true,
                    "transport": "panel", "txn": "txn-gone"
                }),
            ],
        );
        let client = client();
        let server = PanelServer::start(fixture.app()).await;

        let (status, html) = get_text(&client, &format!("{}/activity", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);
        // The Overview IA keeps the id on the call row and shows no purpose the tail cannot proof.
        let start = html
            .find(r#"<ol class="workspace-event-list""#)
            .expect("the workspace event list is drawn");
        let end = html[start..].find("</ol>").expect("the event list closes");
        let events = &html[start..start + end];

        assert!(
            events.contains(r#"data-txn="txn-gone""#),
            "the orphan id still travels with the call: {events}"
        );
        assert!(
            !events.contains("fix the parser"),
            "a claim whose begin left the tail is not invented: {events}"
        );
        assert!(
            events.contains(r#"data-evidence="arguments">(none recorded)<"#),
            "the evidence says no argument was recorded: {events}"
        );
        assert!(
            !events.contains("Committed.") && !events.contains("Aborted."),
            "a missing receipt declares no ending: {events}"
        );
    }

    /// A panel operation audits `args: None`, so the workspace summary's "last call" cannot come
    /// from a `session=` argument. It is attributed by the row's `txn` to the registry's session.
    #[tokio::test]
    async fn the_workspace_summary_finds_a_call_the_panel_wrote() {
        let fixture = fixture("panel-session-last-call", None);
        let client = client();
        let server = PanelServer::start(fixture.app()).await;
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
        let created: Value =
            serde_json::from_str(&response.text().await.expect("the create answer is text"))
                .expect("the create answer is JSON");
        let id = created["id"].as_str().expect("a session id").to_owned();

        let response = client
            .post(format!("{}/api/terminal/{id}/write", server.base_url))
            .header("x-summrise-panel", &token)
            .header("content-type", "application/json")
            .body(json!({ "data": "echo panel\n" }).to_string())
            .send()
            .await
            .expect("the device answers");
        assert_eq!(response.status(), StatusCode::OK);

        let (status, html) = get_text(&client, &format!("{}/panel", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);
        let start = html
            .find("class=\"workspace-session-summary\"")
            .expect("the workspace summarizes the selected session");
        let end = start
            + html[start..]
                .find("</div>")
                .expect("the session summary closes");
        let summary = &html[start..end];

        assert!(
            summary.contains("Last call") && summary.contains("terminal.write"),
            "the panel's own write is the session's last call: {summary}"
        );
        assert!(
            !summary.contains("No call recorded in this window."),
            "the summary no longer claims the window holds no call: {summary}"
        );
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

    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn a_verified_principal_opens_the_panel_page_and_api_without_the_panel_token() {
        use crate::principal::RequestBinding;
        use summrise_protocol::Role;

        let _guard = crate::node::EPOCH_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(
            &"07".repeat(16),
            1,
        ));
        let fixture = fixture("panel-principal-ok", None);
        fixture.store.save(&fixture.store.initial()).expect("state");
        let app = principal_panel_app(&fixture);

        // The panel page itself: loopback, carrying the boot token in its meta tag, and a
        // principal presented with the request changes nothing about that answer.
        let page_binding = RequestBinding::PageApi {
            method: "GET",
            path: "/panel",
            body: None,
        };
        let page_credential = principal_panel_credential(Role::Admin, &page_binding);
        let (status, html) = send_raw(
            app.clone(),
            principal_panel_request("GET", "/panel", Some(&page_credential), None, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "principal reaches the panel page");
        let panel_token =
            panel_meta(&html).expect("the panel supplies its boot token in its meta tag");

        // A protected API read with only the principal header: admitted, 200.
        let workspace_binding = RequestBinding::PageApi {
            method: "GET",
            path: "/api/panel/workspace",
            body: None,
        };
        let credential = principal_panel_credential(Role::Admin, &workspace_binding);
        let (status, value) = send(
            app.clone(),
            principal_panel_request("GET", "/api/panel/workspace", Some(&credential), None, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{value}");

        // The proof is single-use: presenting it again is a replay.
        let (status, _) = send(
            app.clone(),
            principal_panel_request("GET", "/api/panel/workspace", Some(&credential), None, None),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "a replayed proof is refused");

        // The token path does not regress beside the new one.
        let (status, _) = send(
            app,
            principal_panel_request(
                "GET",
                "/api/panel/workspace",
                None,
                Some(&panel_token),
                None,
            ),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the panel token still opens the API"
        );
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

        let (status, html) = send_raw(
            app.clone(),
            principal_panel_request("GET", "/panel", None, None, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let panel_token =
            panel_meta(&html).expect("the panel supplies its boot token in its meta tag");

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

    /// `/api/activity` follows the panel's dual-read: this boot's token first (short-circuit),
    /// then only a verified C1 principal - never the legacy frames-only console grant.
    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn the_activity_route_prefers_the_panel_token_and_admits_only_a_principal() {
        use crate::principal::RequestBinding;
        use ed25519_dalek::Signer;
        use summrise_protocol::Role;

        let _guard = crate::node::EPOCH_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(
            &"07".repeat(16),
            1,
        ));
        let fixture = fixture("activity-principal", None);
        fixture.store.save(&fixture.store.initial()).expect("state");
        let app = principal_panel_app(&fixture);

        let (status, html) = send_raw(
            app.clone(),
            principal_panel_request("GET", "/activity", None, None, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let panel_token = panel_meta(&html).expect("the activity page carries the panel token");

        let binding = RequestBinding::PageApi {
            method: "GET",
            path: "/api/activity",
            body: None,
        };
        let credential = principal_panel_credential(Role::Admin, &binding);

        // Both credentials: the token answers, and the proof is left unconsumed.
        let (status, _) = send(
            app.clone(),
            principal_panel_request(
                "GET",
                "/api/activity",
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
            principal_panel_request("GET", "/api/activity", Some(&credential), None, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "the proof was not burned: {value}");

        // And now it is spent.
        let (status, _) = send(
            app.clone(),
            principal_panel_request("GET", "/api/activity", Some(&credential), None, None),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "a replayed proof is refused");

        // A grant the door itself admits as a legacy frames-only credential is still not a
        // panel credential: the route refuses it.
        let console_key = ed25519_dalek::SigningKey::from_bytes(&[0x44; 32]);
        let grant = summrise_core::grant::Grant {
            device_id: principal_panel_device(),
            tools: vec![crate::ops_console::OPS_FRAMES_TOOL.to_owned()],
            expires_at_ms: now_ms().max(0) as u64 + 60_000,
            allow_destructive: false,
            nonce: "22".repeat(16),
            grant_epoch: 0,
        };
        let signature =
            console_key.sign(summrise_core::grant::canonical_message(&grant).as_bytes());
        let grant_text = serde_json::to_string(&summrise_core::grant::GrantEnvelope {
            grant,
            signature: signature
                .to_bytes()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        })
        .expect("a grant envelope");
        let auth = crate::ops_console::ConsoleAuth {
            device_id: Some(principal_panel_device()),
            key: Some(console_key.verifying_key()),
            c1_verify: true,
            ..crate::ops_console::ConsoleAuth::default()
        };
        let target = format!("panel:{}", principal_panel_device());
        let door = crate::remote::PrincipalDoor::new(&target, &auth.principal_replay, auth.key);
        let mut grant_headers = HeaderMap::new();
        grant_headers.insert(
            crate::ops_console::CONSOLE_GRANT_HEADER,
            grant_text.parse().expect("a header value"),
        );
        let admitted = authorize_page_api(
            Some(&door),
            &auth,
            &grant_headers,
            &binding,
            now_ms().max(0) as u64,
        );
        assert!(
            matches!(admitted, Ok(crate::ops_console::Admission::Legacy)),
            "the grant is a valid legacy admission: {admitted:?}"
        );
        let mut request = Request::builder()
            .method("GET")
            .uri("/api/activity")
            .header(crate::ops_console::CONSOLE_GRANT_HEADER, &grant_text)
            .body(Body::empty())
            .expect("the request builds");
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 23_456))));
        let (status, value) = send(app, request).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(value["error"], "unauthorized");
    }

    async fn activity_query(
        client: &reqwest::Client,
        base_url: &str,
        token: &str,
        query: &str,
    ) -> (StatusCode, Value) {
        let response = client
            .get(format!("{base_url}/api/activity{query}"))
            .header("x-summrise-panel", token)
            .send()
            .await
            .expect("the activity route answers");
        let status = response.status();
        let text = response.text().await.expect("the answer is text");

        (
            status,
            serde_json::from_str(&text).expect("the answer is JSON"),
        )
    }

    async fn activity_answer(
        client: &reqwest::Client,
        base_url: &str,
        token: &str,
        after: &str,
        limit: u64,
    ) -> (StatusCode, Value) {
        activity_query(
            client,
            base_url,
            token,
            &format!("?after={after}&limit={limit}"),
        )
        .await
    }

    #[tokio::test]
    async fn the_transcript_page_is_loopback_only_and_needs_the_panel_token() {
        let fixture = fixture("activity-loopback", None);
        write_audit(
            &fixture,
            &[
                call_begin(1, 1_761_566_401_000, "files.list", None),
                call_end(1, 1_761_566_401_100, true, None),
            ],
        );
        let app = fixture.app();
        let remote = SocketAddr::from(([203, 0, 113, 10], 40_123));

        // The page carries this boot's token, so a request that reached the listener through
        // something else gets no page.
        let mut request = get("/activity", None);
        request.extensions_mut().insert(ConnectInfo(remote));
        let response = app
            .clone()
            .oneshot(request)
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("the refusal is readable");
        let refusal: Value = serde_json::from_slice(&bytes).expect("the refusal is JSON");
        assert_eq!(refusal, json!({ "error": "loopback_only" }));

        let mut request = get("/activity", None);
        request
            .extensions_mut()
            .insert(ConnectInfo(loopback_addr(0)));
        let response = app
            .clone()
            .oneshot(request)
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("the page is readable");
        let html = String::from_utf8_lossy(&bytes).into_owned();
        let token = panel_meta(&html).expect("the transcript carries this boot's token");
        assert_eq!(token.len(), 64, "the token is 32 bytes as hex: {token}");
        assert!(
            token
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
            "the token is lowercase hex: {token}"
        );
        assert_eq!(
            html.matches(&token).count(),
            3,
            "the token appears in the meta tag and the two panel forms, nowhere else"
        );
        assert_eq!(
            html.matches(&format!(r#"name="panel_token" value="{token}""#))
                .count(),
            2,
            "both native POST forms carry this boot's token"
        );

        // The streaming route is the other half of the same page: without the panel token it is
        // refused even on loopback.
        let mut request = get("/api/activity", None);
        request
            .extensions_mut()
            .insert(ConnectInfo(loopback_addr(0)));
        let (status, answer) = send(app.clone(), request).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(answer, json!({ "error": "unauthorized" }));

        // The right token on the wrong peer is still refused: the token exists only on this machine.
        let mut request = Request::builder()
            .method("GET")
            .uri("/api/activity")
            .header("x-summrise-panel", &token)
            .body(Body::empty())
            .expect("the request builds");
        request.extensions_mut().insert(ConnectInfo(remote));
        let (status, answer) = send(app, request).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(answer, json!({ "error": "loopback_only" }));
    }

    #[tokio::test]
    async fn the_transcript_run_detail_names_the_session_and_the_command() {
        let fixture = fixture("activity-run-detail", None);
        write_audit(
            &fixture,
            &[
                call_begin(
                    1,
                    1_761_566_401_000,
                    "terminal.write",
                    Some("session=session-1"),
                ),
                call_end(1, 1_761_566_401_100, true, None),
                call_begin(2, 1_761_566_402_000, "runs.exec", Some("echo srm_deadbeef")),
                call_end(2, 1_761_566_402_040, true, Some("run-1")),
            ],
        );
        let record = serde_json::json!({
            "id": "run-1",
            "command": "cmd /c echo srm_deadbeef0123456789",
            "args": [],
            "cwd": "C:\\ProgramData\\Summrise\\workspace",
            "exit_code": 0,
            "timed_out": false,
            "duration_ms": 42,
            "started_at_ms": 1_761_566_402_000u64,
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
        let (status, html) = get_text(&client, &format!("{}/activity", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);
        let token = panel_meta(&html).expect("the page carries the panel token");

        // The Overview IA attributes the terminal call on its event row; a run is shown by its own
        // tool evidence, while its id and command stay on the run-detail route below.
        let events_at = html
            .find(r#"<ol class="workspace-event-list""#)
            .expect("the workspace event list is drawn");
        let events_end = html[events_at..].find("</ol>").expect("the list closes");
        let events = &html[events_at..events_at + events_end];
        // The Overview IA shows only recorded sessions the registry knows; the audit row is the
        // authority for this call's explicit session argument.
        let audit = fs::read_to_string(fixture.config.data.join("events.jsonl"))
            .expect("the audit is written");
        assert!(
            audit.lines().any(|line| {
                let row: Value = serde_json::from_str(line).expect("an audit line is JSON");
                row["tool"] == json!("terminal.write") && row["args"] == json!("session=session-1")
            }),
            "the terminal call names its session: {audit}"
        );
        assert!(
            events.contains(r#"data-evidence="tool">runs.exec<"#)
                && events.contains("echo srm_deadbeef"),
            "the run call carries its own command as evidence: {events}"
        );

        let answer = client
            .get(format!("{}/api/runs/run-1", server.base_url))
            .header("x-summrise-panel", &token)
            .send()
            .await
            .expect("the run detail route answers");
        assert_eq!(answer.status(), StatusCode::OK);
        let body: Value = serde_json::from_str(&answer.text().await.expect("the answer is text"))
            .expect("the answer is JSON");
        assert_eq!(
            body["run"]["command"], "cmd /c echo srm_deadbeef0123456789",
            "the expand reads the command the audit deliberately does not carry: {body}"
        );
        assert_eq!(
            body["run"]["id"],
            json!("run-1"),
            "the run the page's event named is the one the detail route resolves: {body}"
        );
    }

    #[tokio::test]
    async fn the_activity_route_streams_rows_after_a_cursor_and_reports_more() {
        let fixture = fixture("activity-cursor", None);
        let at = 1_761_566_401_000;
        write_audit(
            &fixture,
            &[
                call_begin(1, at, "runs.exec", Some("echo one")),
                call_end(1, at + 100, true, Some("run-1")),
                call_begin(2, at + 1_000, "files.read", Some("notes.txt")),
                call_end(2, at + 1_100, true, None),
                call_begin(3, at + 2_000, "terminal.write", Some("session=session-1")),
                call_end(3, at + 2_100, true, None),
            ],
        );
        let client = client();
        let server = PanelServer::start(fixture.app()).await;
        let (status, html) = get_text(&client, &format!("{}/activity", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);
        let token = panel_meta(&html).expect("the page carries the panel token");
        // The Overview IA dropped the page's `data-boot`; the router's own boot is the cursor id.
        let boot = test_boot().to_string();

        let (status, first) =
            activity_answer(&client, &server.base_url, &token, &format!("{boot}.0"), 2).await;
        assert_eq!(status, StatusCode::OK);
        let rows = first["rows"].as_array().expect("the page carries rows");
        assert_eq!(rows.len(), 2, "the limit is the page size: {first}");
        assert_eq!(rows[0]["tool"], "runs.exec", "oldest first: {first}");
        assert_eq!(rows[1]["tool"], "files.read", "oldest first: {first}");
        assert_eq!(first["more"], true, "a third row is not in this page");

        let next = first["next"].as_u64().expect("the page carries its cursor");
        let (status, second) = activity_answer(
            &client,
            &server.base_url,
            &token,
            &format!("{boot}.{next}"),
            2,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let rows = second["rows"].as_array().expect("the page carries rows");
        assert_eq!(
            rows.last().map(|row| row["tool"].clone()),
            Some(json!("terminal.write")),
            "the rest of the record ends with the third call: {second}"
        );
        assert!(
            rows.iter().any(|row| row["id"] == json!(3)),
            "the third call is not skipped: {second}"
        );
        assert_eq!(second["more"], false, "nothing follows the last row");

        // A cursor from another boot is not this boot's numbering: the route answers the newest
        // window rather than nothing for a page whose cursor is stale.
        let stale = boot
            .parse::<u64>()
            .expect("the boot id is decimal")
            .saturating_add(1);
        let (status, restarted) =
            activity_answer(&client, &server.base_url, &token, &format!("{stale}.0"), 2).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            !restarted["rows"]
                .as_array()
                .expect("the page carries rows")
                .is_empty(),
            "a stale cursor still answers rows: {restarted}"
        );
    }

    #[tokio::test]
    async fn the_activity_route_needs_the_panel_token() {
        let fixture = fixture("activity-token", None);
        write_audit(
            &fixture,
            &[
                call_begin(1, 1_761_566_401_000, "files.list", None),
                call_end(1, 1_761_566_401_100, true, None),
                call_begin(2, 1_761_566_402_000, "runs.exec", Some("false")),
                call_end(2, 1_761_566_402_100, false, None),
                call_begin(3, 1_761_566_403_000, "terminal.write", None),
            ],
        );
        let client = client();
        let server = PanelServer::start(fixture.app()).await;
        let (status, html) = get_text(&client, &format!("{}/activity", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);
        let token = panel_meta(&html).expect("the page carries the panel token");

        let anonymous = client
            .get(format!("{}/api/activity", server.base_url))
            .send()
            .await
            .expect("the anonymous request runs");
        assert_eq!(anonymous.status(), StatusCode::FORBIDDEN);

        let wrong = format!(
            "{}{}",
            if token.starts_with('0') { '1' } else { '0' },
            &token[1..]
        );
        let refused = client
            .get(format!("{}/api/activity", server.base_url))
            .header("x-summrise-panel", &wrong)
            .send()
            .await
            .expect("the refused request runs");
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);

        let answer = client
            .get(format!("{}/api/activity", server.base_url))
            .header("x-summrise-panel", &token)
            .send()
            .await
            .expect("the authorized request runs");
        assert_eq!(answer.status(), StatusCode::OK);
        let text = answer.text().await.expect("the answer is text");
        let body: Value = serde_json::from_str(&text).expect("the answer is JSON");
        let object = body.as_object().expect("the answer is an object");
        assert_eq!(
            object.len(),
            4,
            "the answer is exactly rows, next, more and counts: {text}"
        );
        for key in ["rows", "next", "more", "counts"] {
            assert!(object.contains_key(key), "the answer carries {key}: {text}");
        }
        assert_eq!(body["counts"]["total"], 3, "{text}");
        assert_eq!(body["counts"]["failed"], 1, "{text}");
        assert_eq!(body["counts"]["groups"]["files"], 1, "{text}");
        assert_eq!(body["counts"]["groups"]["runs"], 1, "{text}");
        assert_eq!(body["counts"]["groups"]["terminal"], 1, "{text}");
        assert_eq!(body["counts"]["groups"]["other"], 0, "{text}");
        let rows = body["rows"].as_array().expect("the answer carries rows");
        assert_eq!(rows.len(), 3, "{text}");
        assert!(
            rows[0]["end_seq"].is_u64(),
            "a completed row carries its end sequence: {text}"
        );
        assert!(
            rows[1]["end_seq"].is_u64(),
            "a completed row carries its end sequence: {text}"
        );
        assert_eq!(
            rows[2]["end_seq"],
            Value::Null,
            "a running row's end sequence is null: {text}"
        );
        assert!(
            !text.contains(&token),
            "the page token never travels in the body: {text}"
        );
    }

    /// `?txn=<id>` names the expanded entry; without it, the newest entry is the default (no
    /// working record exists on this fixture).
    #[tokio::test]
    async fn the_activity_page_expands_the_transaction_the_query_names() {
        let fixture = fixture("activity-txn", None);
        let at = 1_761_566_400_000u64;
        let lines = vec![
            json!({
                "id": 1, "ts_ms": at, "event": "begin", "tool": "txn.begin",
                "decision": "allow", "transport": "loopback", "args": "purpose=fix the parser"
            }),
            json!({
                "id": 1, "ts_ms": at + 5, "event": "end", "ok": true,
                "outcome": "started", "transport": "loopback", "txn": "txn-1"
            }),
            json!({
                "id": 2, "ts_ms": at + 1_000, "event": "begin", "tool": "files.read",
                "decision": "allow", "transport": "loopback", "txn": "txn-1"
            }),
            json!({
                "id": 2, "ts_ms": at + 1_100, "event": "end", "ok": true,
                "transport": "loopback", "txn": "txn-1"
            }),
            json!({
                "id": 3, "ts_ms": at + 30_000, "event": "begin", "tool": "txn.begin",
                "decision": "allow", "transport": "loopback", "args": "purpose=verify the suite"
            }),
            json!({
                "id": 3, "ts_ms": at + 30_005, "event": "end", "ok": true,
                "outcome": "started", "transport": "loopback", "txn": "txn-2"
            }),
            json!({
                "id": 4, "ts_ms": at + 31_000, "event": "begin", "tool": "files.list",
                "decision": "allow", "transport": "loopback", "txn": "txn-2"
            }),
            json!({
                "id": 4, "ts_ms": at + 31_100, "event": "end", "ok": true,
                "transport": "loopback", "txn": "txn-2"
            }),
        ];
        write_audit(&fixture, &lines);
        let client = client();
        let server = PanelServer::start(fixture.app()).await;

        let (status, default) = get_text(&client, &format!("{}/activity", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);
        // The single Overview IA has one flat event list: both retained transactions appear as
        // evidence, and `?txn=` is a legacy hint that cannot hide or invent a second expansion.
        assert!(
            default.contains(r#"data-evidence="transaction">txn-1<"#)
                && default.contains(r#"data-evidence="transaction">txn-2<"#)
                && default.contains("purpose=fix the parser")
                && default.contains("purpose=verify the suite"),
            "both transactions keep their own claim in the newest window: {default}"
        );

        let (status, selected) =
            get_text(&client, &format!("{}/activity?txn=txn-1", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            selected.contains(r#"data-evidence="transaction">txn-1<"#)
                && selected.contains(r#"data-evidence="transaction">txn-2<"#),
            "the named transaction is present and the other is not substituted: {selected}"
        );
        assert!(
            !selected.contains(r#"data-txn="txn-1" data-expanded="#),
            "the Overview IA has no second expanded ledger: {selected}"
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

    /// The JSON-RPC message in a streamable-HTTP answer: its last non-empty SSE `data:` line.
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

    /// The document is the session the query names: its goal is the title, and a session the record
    /// does not know is named as missing rather than silently replaced by another.
    #[tokio::test]
    async fn the_activity_page_is_the_document_of_the_session_the_query_names() {
        let fixture = fixture("activity-session-query", Some(&token_hex()));
        let client = client();
        let server = PanelServer::start(fixture.app()).await;
        let mut mcp = McpClient::start(&server.base_url, &token_hex()).await;
        let first = mcp
            .call(
                "terminal.create",
                json!({ "kind": "pty", "goal": "read the installer's config" }),
            )
            .await;
        let first = first["id"].as_str().expect("a session id").to_owned();
        let second = mcp
            .call(
                "terminal.create",
                json!({ "kind": "pty", "goal": "ship the spine this week" }),
            )
            .await;
        let second = second["id"].as_str().expect("a session id").to_owned();
        assert_ne!(first, second, "two sessions were opened");

        let (status, html) = get_text(
            &client,
            &format!("{}/activity?session={second}", server.base_url),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        // The Overview IA selects one workspace session: its link is marked active and its own
        // goal is the summary, with no second session's claim mixed in.
        assert!(
            html.contains(&format!(
                r#"data-session="{second}" data-active-session="true""#
            )),
            "the query selects its session: {html}"
        );
        let summary_at = html
            .find(r#"<div class="workspace-session-summary""#)
            .expect("the selected session's summary is drawn");
        let summary_end = html[summary_at..]
            .find("</div>")
            .expect("the session summary closes");
        let summary = &html[summary_at..summary_at + summary_end];
        assert!(
            summary.contains(&format!("<h3>{second}</h3>")),
            "the selected session owns the summary: {summary}"
        );
        assert!(
            summary.contains("ship the spine this week"),
            "the selected session's goal is shown: {summary}"
        );
        assert!(
            !summary.contains("read the installer's config"),
            "another session's goal is never shown: {summary}"
        );

        let (status, html) = get_text(
            &client,
            &format!("{}/activity?session=nope", server.base_url),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            html.contains(
                "Session nope is not in this workspace window. No other Session was substituted."
            ),
            "the page names the session the query asked for: {html}"
        );
        assert!(
            html.contains(r#"role="alert""#),
            "the unknown session is announced: {html}"
        );
        assert!(
            !html.contains(r#"<div class="workspace-session-summary""#),
            "a session the record does not know substitutes no other session: {html}"
        );
    }

    fn activity_app(fixture: &Fixture, device: &crate::mcp::DeviceServer) -> Router {
        let state = AppState {
            token: None,
            store: fixture.store.clone(),
            release: fixture.config.release(),
            helper: None,
            data: fixture.config.data.clone(),
            files_root: fixture.config.files_root.clone(),
            port: 0,
            panel_token: "test-panel-token".to_owned(),
            boot: 1,
            audit: Arc::new(crate::mcp::Audit::new(&fixture.config.data)),
            supervised: false,
            restart: restart::none(),
            terminal: device.terminal_registry(),
            browser: Arc::new(browser::BrowserRegistry::new(
                &fixture.config.data,
                &fixture.config.install,
            )),
            txns: Arc::clone(device.txns()),
            baselines: Arc::new(Baselines::new()),
            bus: None,
            console_auth: crate::ops_console::ConsoleAuth::default(),
        };
        Router::new()
            .route("/activity", axum::routing::get(activity_page))
            .with_state(state)
    }

    async fn client_session_call(
        device: &crate::mcp::DeviceServer,
        tool: &str,
        arguments: Value,
    ) -> Value {
        let scopes = vec!["*".to_owned()];
        let reply = device
            .handle(
                &json!({
                    "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": { "name": tool, "arguments": arguments }
                }),
                crate::mcp::Caller::Console {
                    token_id: "session-client",
                    scopes: &scopes,
                    allow_destructive: true,
                    arrival: crate::mcp::Arrival::Console,
                    trace: None,
                },
            )
            .await;
        assert_eq!(reply["result"]["isError"], false, "{tool}: {reply}");
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    /// Run the real dispatcher and serve its retained audit through the normal activity route.
    /// This keeps client policy, child outcomes, receipts and the page's facts on the same registries.
    #[tokio::test]
    async fn activity_process_effects_follow_real_execution_and_policy() {
        let fixture = fixture("activity-real-processes", None);
        let device = crate::mcp::DeviceServer::new(&fixture.config, terminal::Limits::default());
        let scopes = vec!["*".to_owned()];
        let caller = crate::mcp::Caller::Console {
            token_id: "process-client",
            scopes: &scopes,
            allow_destructive: true,
            arrival: crate::mcp::Arrival::Console,
            trace: None,
        };
        let create = device
            .handle(
                &json!({
                    "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": { "name": "terminal.create", "arguments": { "kind": "pty" } }
                }),
                caller,
            )
            .await;
        let created: Value =
            serde_json::from_str(create["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        let session = created["id"]
            .as_str()
            .expect("client creates a real session");
        let server = PanelServer::start(activity_app(&fixture, &device)).await;
        let http = client();
        let timeout_command = if cfg!(windows) {
            "ping -n 5 127.0.0.1 >NUL"
        } else {
            "sleep 5"
        };
        let denied_scopes = vec!["files.*".to_owned()];
        let cases = [
            (
                "nonzero",
                json!({"command": "exit 7", "shell": true}),
                true,
                true,
                1,
                1,
                0,
            ),
            (
                "timeout",
                json!({"command": timeout_command, "shell": true, "timeout_ms": 50}),
                true,
                true,
                1,
                1,
                0,
            ),
            (
                "missing-program",
                json!({"command": "summrise-no-such-process-round27"}),
                true,
                true,
                0,
                1,
                0,
            ),
            (
                "invalid-cwd",
                json!({"command": "unused", "cwd": "../"}),
                true,
                true,
                0,
                1,
                0,
            ),
            ("arguments", json!({"command": 7}), true, true, 0, 1, 0),
            (
                "approval",
                json!({"command": "exit 0", "shell": true}),
                true,
                false,
                0,
                0,
                1,
            ),
            (
                "denied",
                json!({"command": "exit 0", "shell": true}),
                false,
                true,
                0,
                0,
                1,
            ),
        ];
        for (label, mut arguments, covered, consent, _processes, calls, refusals) in cases {
            let begun = device.handle(&json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": "txn.begin", "arguments": { "session": session, "purpose": label } }
            }), caller).await;
            let begun: Value =
                serde_json::from_str(begun["result"]["content"][0]["text"].as_str().unwrap())
                    .unwrap();
            let txn = begun["txn"].as_str().unwrap();
            arguments["txn"] = json!(txn);
            let reply = device
                .handle(
                    &json!({
                        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                        "params": { "name": "runs.exec", "arguments": arguments }
                    }),
                    crate::mcp::Caller::Console {
                        token_id: "process-client",
                        scopes: if covered { &scopes } else { &denied_scopes },
                        allow_destructive: consent,
                        arrival: crate::mcp::Arrival::Console,
                        trace: None,
                    },
                )
                .await;
            if label == "arguments" {
                assert_eq!(reply["error"]["code"], -32602, "{label}: {reply}");
            } else if refusals == 0 {
                assert_eq!(reply["result"]["isError"], true, "{label}: {reply}");
            } else {
                assert!(reply["error"].is_object(), "{label}: {reply}");
            }
            let committed = device
                .handle(
                    &json!({
                        "jsonrpc": "2.0", "id": 4, "method": "tools/call",
                        "params": { "name": "txn.commit", "arguments": { "txn": txn } }
                    }),
                    caller,
                )
                .await;
            let receipt: Value =
                serde_json::from_str(committed["result"]["content"][0]["text"].as_str().unwrap())
                    .unwrap();
            assert_eq!(receipt["observed"]["calls"], calls, "{label}: {receipt}");
            assert_eq!(
                receipt["observed"]["failures"],
                if refusals == 0 { 1 } else { 0 },
                "{label}: {receipt}"
            );
            assert_eq!(
                receipt["observed"]["refusals"], refusals,
                "{label}: {receipt}"
            );
            let (status, html) = get_text(
                &http,
                &format!("{}/activity?session={session}&txn={txn}", server.base_url),
            )
            .await;
            assert_eq!(status, StatusCode::OK);
            // The single Overview IA paints one typed event list. The dispatcher's own receipt above
            // owns the counts; the page's job is to show the real run as evidence in that list.
            let start = html
                .find(r#"<ol class="workspace-event-list""#)
                .expect("the workspace event list is drawn");
            let end = html[start..].find("</ol>").expect("the event list closes");
            let events = &html[start..start + end];
            assert!(
                events.contains(&format!(r#"data-txn="{txn}""#)),
                "{label}: the transaction is visible in the workspace feed: {events}"
            );
            assert!(
                events.contains(r#"data-evidence="tool">runs.exec<"#),
                "{label}: the run is shown as its own evidence row: {events}"
            );
            assert!(
                if refusals > 0 {
                    events.contains(r#"data-status="refused""#)
                } else {
                    events.contains(r#"data-status="failed""#)
                },
                "{label}: policy decides the row's status: {events}"
            );
            // The legacy effects sentence belongs to the removed ledger renderer, not to this page.
            assert!(
                !events.contains("processes ") && !events.contains("Observed in this window:"),
                "{label}: the Overview IA prints typed cards, not the legacy effects line: {events}"
            );
        }
    }

    #[tokio::test]
    async fn activity_closed_session_goal_is_unavailable() {
        let fixture = fixture("activity-closed-goal", Some(&token_hex()));
        let (app, txns) = fixture.app_and_txns();
        let http = client();
        let server = PanelServer::start(app).await;
        let mut mcp = McpClient::start(&server.base_url, &token_hex()).await;
        let created = mcp
            .call(
                "terminal.create",
                json!({"kind": "pty", "goal": "original session goal"}),
            )
            .await;
        let session = created["id"].as_str().unwrap();
        let begun = mcp
            .call(
                "txn.begin",
                json!({"session": session, "purpose": "retained purpose"}),
            )
            .await;
        let txn = begun["txn"].as_str().unwrap();
        mcp.call("terminal.write", json!({"id": session, "data": "\n"}))
            .await;
        let closed = mcp.call("terminal.close", json!({"id": session})).await;
        assert_eq!(closed["txn_aborted"], txn);
        let record = txns
            .get(&TxnId::new(txn))
            .expect("the aborted transaction is retained");
        assert_eq!(record.state(), TxnState::Aborted);
        assert_eq!(record.reason(), Some("the terminal session closed"));
        assert_eq!(
            record.goal_at_start().map(|goal| goal.text()),
            Some("original session goal")
        );

        let (status, html) = get_text(
            &http,
            &format!("{}/activity?session={session}&txn={txn}", server.base_url),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        // A closed session's goal is not carried into the Overview summary; the aborted record's
        // purpose stays as the event's own evidence instead of a second ledger.
        let summary_at = html
            .find(r#"<div class="workspace-session-summary""#)
            .expect("the session summary is drawn");
        let summary_end = html[summary_at..]
            .find("</div>")
            .expect("the session summary closes");
        let summary = &html[summary_at..summary_at + summary_end];
        assert!(
            summary.contains(&format!("<h3>{session}</h3>")),
            "the closed session is still named: {summary}"
        );
        assert!(
            summary.contains(r#"class="workspace-goal none""#)
                && !summary.contains("original session goal")
                && !summary.contains("retained purpose"),
            "the goal the record no longer holds is not invented: {summary}"
        );
        let events_at = html
            .find(r#"<ol class="workspace-event-list""#)
            .expect("the workspace event list is drawn");
        let events_end = html[events_at..].find("</ol>").expect("the list closes");
        let events = &html[events_at..events_at + events_end];
        assert!(
            events.contains(&format!(r#"data-txn="{txn}""#)),
            "the session's aborted record remains among the events: {events}"
        );
        // The Overview IA bounds the event list to the newest window; the retained record itself is
        // the authority for the claim the removed ledger renderer used to print.
        assert_eq!(
            txns.get(&TxnId::new(txn))
                .expect("the aborted transaction is retained")
                .purpose(),
            "retained purpose",
            "the aborted record still carries its own claim"
        );
    }

    #[tokio::test]
    async fn activity_selects_session_with_newest_transaction_backed_machine_work() {
        let fixture = fixture("activity-machine-recency", None);
        let device = crate::mcp::DeviceServer::new(&fixture.config, terminal::Limits::default());
        let http = client();
        let server = PanelServer::start(activity_app(&fixture, &device)).await;
        let first = client_session_call(
            &device,
            "terminal.create",
            json!({"kind": "pty", "goal": "newest machine work"}),
        )
        .await;
        let first = first["id"].as_str().unwrap();
        let second = client_session_call(
            &device,
            "terminal.create",
            json!({"kind": "pty", "goal": "older terminal work"}),
        )
        .await;
        let second = second["id"].as_str().unwrap();
        let older = client_session_call(
            &device,
            "txn.begin",
            json!({"session": second, "purpose": "terminal work"}),
        )
        .await;
        let older = older["txn"].as_str().unwrap();
        client_session_call(&device, "terminal.read", json!({"id": second})).await;
        let newest = client_session_call(
            &device,
            "txn.begin",
            json!({"session": first, "purpose": "machine work"}),
        )
        .await;
        let newest = newest["txn"].as_str().unwrap();
        client_session_call(&device, "files.list", json!({"path": "", "txn": newest})).await;
        // An unrelated id/session-looking string in a run command cannot move it to session B.
        client_session_call(&device, "runs.exec", json!({"command": format!("echo id={second} session={second}"), "shell": true, "txn": newest})).await;
        let (_, working) = get_text(&http, &format!("{}/activity", server.base_url)).await;
        // The Overview IA marks the one selected session and shows its own goal in the summary.
        assert!(
            working.contains(&format!(
                r#"data-session="{first}" data-active-session="true""#
            )),
            "working selection: {working}"
        );
        assert!(
            working.contains("newest machine work") && !working.contains("older terminal work"),
            "the working record's goal is the summary: {working}"
        );

        client_session_call(&device, "txn.commit", json!({"txn": older})).await;
        client_session_call(&device, "txn.commit", json!({"txn": newest})).await;
        let (_, committed) = get_text(&http, &format!("{}/activity", server.base_url)).await;
        assert!(
            committed.contains(&format!(
                r#"data-session="{first}" data-active-session="true""#
            )),
            "closed transaction selection: {committed}"
        );
        assert!(
            committed.contains("newest machine work") && !committed.contains("older terminal work"),
            "the committed record's goal is the summary: {committed}"
        );
        // Exempt terminal operations still attribute their explicit session without a txn.
        client_session_call(
            &device,
            "terminal.goal",
            json!({"id": second, "action": "clear"}),
        )
        .await;
        let (_, terminal) = get_text(&http, &format!("{}/activity", server.base_url)).await;
        assert!(
            terminal.contains(&format!(
                r#"data-session="{second}" data-active-session="true""#
            )),
            "terminal fallback selects the session whose goal was cleared: {terminal}"
        );
        assert!(
            terminal.contains(r#"class="workspace-goal none""#)
                && terminal.contains("No goal set."),
            "a known goal cleared is shown as unset: {terminal}"
        );
    }

    #[tokio::test]
    async fn the_activity_page_ignores_a_theme_query() {
        let fixture = fixture("activity-one-palette", None);
        let client = client();
        let server = PanelServer::start(fixture.app()).await;

        let (status, plain) = get_text(&client, &format!("{}/activity", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);

        let (status, asked) =
            get_text(&client, &format!("{}/activity?theme=dark", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);
        // The page carries the second the device started, so two reads can straddle a second
        // boundary: compare everything else byte for byte.
        fn without_started_at(page: &str) -> String {
            const FIELD: &str = "\"startedAt\":\"";
            let mut out = String::with_capacity(page.len());
            let mut rest = page;
            while let Some(at) = rest.find(FIELD) {
                out.push_str(&rest[..at + FIELD.len()]);
                rest = &rest[at + FIELD.len()..];
                match rest.find('"') {
                    Some(end) => rest = &rest[end..],
                    None => break,
                }
            }
            out.push_str(rest);
            out
        }
        assert_eq!(
            without_started_at(&asked),
            without_started_at(&plain),
            "a theme query changes no byte of the page: the product has one palette"
        );
        assert!(
            !asked.contains("data-theme"),
            "the page declares no theme attribute"
        );
    }

    #[tokio::test]
    async fn the_activity_route_returns_the_newest_rows_without_a_cursor() {
        let fixture = fixture("activity-newest", None);
        let at = 1_761_566_400_000u64;
        let mut lines = Vec::with_capacity(120);
        for index in 1..=60u64 {
            let start = at + index * 1_000;
            lines.push(call_begin(index, start, "files.list", None));
            lines.push(call_end(index, start + 100, true, None));
        }
        write_audit(&fixture, &lines);
        let client = client();
        let server = PanelServer::start(fixture.app()).await;
        let token = served_token(&client, &server).await;

        // No cursor: the newest 50 rows by default, oldest first, and older rows remain.
        let (status, answer) = activity_query(&client, &server.base_url, &token, "").await;
        assert_eq!(status, StatusCode::OK);
        let rows = answer["rows"].as_array().expect("the answer carries rows");
        assert_eq!(rows.len(), 50, "the default page is 50 rows: {answer}");
        assert_eq!(
            rows[0]["id"], 11,
            "the newest window, still oldest first: {answer}"
        );
        assert_eq!(rows[49]["id"], 60, "{answer}");
        assert_eq!(answer["more"], true, "ten older rows remain");
        assert_eq!(
            answer["counts"]["total"], 60,
            "the counts cover the window, not the page"
        );

        // limit=0 clamps up to one row: the newest.
        let (status, one) = activity_query(&client, &server.base_url, &token, "?limit=0").await;
        assert_eq!(status, StatusCode::OK);
        let rows = one["rows"].as_array().expect("the answer carries rows");
        assert_eq!(rows.len(), 1, "{one}");
        assert_eq!(rows[0]["id"], 60, "the newest row: {one}");

        // limit=999 is bounded by this window's 60 rows; the 200 cap is unit-tested.
        let (status, all) = activity_query(&client, &server.base_url, &token, "?limit=999").await;
        assert_eq!(status, StatusCode::OK);
        let rows = all["rows"].as_array().expect("the answer carries rows");
        assert_eq!(rows.len(), 60, "{all}");
        assert_eq!(rows[0]["id"], 1, "{all}");
        assert_eq!(rows[59]["id"], 60, "{all}");
        assert_eq!(all["more"], false, "{all}");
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

        // The token is only reachable on loopback: reading the same router from a remote peer gets
        // no page, because the page carries this boot's credential.
        let mut local = get("/", None);
        local.extensions_mut().insert(ConnectInfo(loopback_addr(0)));
        let response = app
            .clone()
            .oneshot(local)
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("the page is readable");
        let html = String::from_utf8_lossy(&bytes).into_owned();
        let token = panel_meta(&html).expect("the loopback read carries the token");

        let mut request = get("/", None);
        request.extensions_mut().insert(ConnectInfo(remote));
        let response = app
            .clone()
            .oneshot(request)
            .await
            .expect("the router answers");
        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "the page carries this boot's token; a non-loopback reader gets no page"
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

    #[test]
    fn panel_terminal_read_projects_live_and_ended_snapshot_facts() {
        for (alive, exit_code, signal) in [
            (true, None, None),
            (false, Some(7), None),
            (false, None, Some("SIGTERM")),
            (false, None, None),
        ] {
            let answer = terminal::ReadAnswer {
                data: b"same snapshot\n".to_vec(),
                cursor: 73,
                alive,
                end: terminal::EndFacts {
                    exit_code,
                    signal: signal.map(str::to_owned),
                },
            };
            let wire = panel_read_answer(&answer);
            assert_eq!(
                wire["alive"],
                json!(alive),
                "the snapshot's liveness must reach the view"
            );
            assert_eq!(wire.get("exit_code"), Some(&json!(exit_code)));
            assert_eq!(wire.get("signal"), Some(&json!(signal)));
            assert_eq!(wire["cursor"], 73);
            assert_eq!(wire["text"], "same snapshot\n");
        }
    }

    #[tokio::test]
    async fn panel_terminal_read_exposes_a_real_temporary_pty_exit() {
        let fixture = fixture("panel-read-exit-projection", None);
        let http = client();
        let server = DeviceUiServer(PanelServer::start(fixture.app()).await);
        let token = served_token(&http, &server.0).await;
        let created = http
            .post(format!("{}/api/terminal/create", server.0.base_url))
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
            .post(format!("{}/api/terminal/{id}/write", server.0.base_url))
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
                    server.0.base_url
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
            .post(format!("{}/api/terminal/{id}/close", server.0.base_url))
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
    fn a_split_character_survives_the_read_answer_as_bytes() {
        // Two reads whose boundary falls inside one three-byte character. The text fields are
        // lossy on purpose (an operator reading a log wants words, not bytes), and the base64
        // fields are what a terminal replays: joined, they are the character again.
        let character = "中".as_bytes();
        let first = panel_read_answer(&terminal::ReadAnswer {
            data: character[..1].to_vec(),
            cursor: 1,
            alive: true,
            end: terminal::EndFacts::default(),
        });
        let second = panel_read_answer(&terminal::ReadAnswer {
            data: character[1..].to_vec(),
            cursor: 3,
            alive: true,
            end: terminal::EndFacts::default(),
        });
        assert!(
            first["text"].as_str().expect("text").contains('\u{fffd}'),
            "the split half is the replacement character in the text"
        );
        let mut joined = Vec::new();
        for answer in [&first, &second] {
            let encoded = answer["data_base64"].as_str().expect("the bytes");
            joined.extend(
                base64::Engine::decode(&base64::engine::general_purpose::STANDARD, encoded)
                    .expect("valid base64"),
            );
        }
        assert_eq!(joined, character, "the bytes rejoin into the character");
        assert_eq!(second["cursor"].as_u64(), Some(3));
    }

    #[test]
    fn the_panel_terminal_attaches_a_session_that_is_already_running() {
        // The route answers `{sessions:[…]}`; a reload must use that shape rather than leave the
        // canvas empty while the server-rendered card says a session exists.
        assert!(PANEL_TERMINAL_JS.contains("attachExisting"));
        assert!(PANEL_TERMINAL_JS.contains("answer.sessions"));
        assert!(PANEL_TERMINAL_JS.contains("alive === false"));
        assert!(
            PANEL_TERMINAL_JS.contains("wait_ms=15000"),
            "the panel read long-polls instead of asking again every 150 ms"
        );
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
    async fn the_panel_workspace_reads_the_device_own_audit() {
        let fixture = fixture("panel-timeline", None);
        let mut text = String::new();
        for index in 0..250u64 {
            let at = 1_761_566_400_000 + index * 1_000;
            text.push_str(&format!(
                "{}\n{}\n",
                json!({
                    "id": index,
                    "ts_ms": at,
                    "event": "begin",
                    "tool": if index % 2 == 0 { "host.facts" } else { "runs.exec" },
                    "decision": "allow",
                    "transport": "loopback"
                }),
                json!({
                    "id": index,
                    "ts_ms": at + 500,
                    "event": "end",
                    "ok": index % 13 != 0,
                    "transport": "loopback"
                })
            ));
        }
        fs::write(fixture.config.data.join("events.jsonl"), text)
            .expect("the audit fixture is written");
        let server = PanelServer::start(fixture.app()).await;
        let (status, html) = get_text(&client(), &format!("{}/panel", server.base_url)).await;

        assert_eq!(status, StatusCode::OK);
        assert!(
            html.contains("The newest 200 lines; older lines are not shown."),
            "the route tells the page the read was cut: {html}"
        );
        assert!(
            html.contains("id=\"workspace-events\""),
            "the device audit feeds the workspace activity pane: {html}"
        );
        assert!(
            html.contains("data-status=\"failed\""),
            "the audit's `ok: false` is a failed workspace event: {html}"
        );
        assert!(
            html.contains("Ran a command"),
            "the newest command is drawn with its natural-language summary: {html}"
        );
        assert!(!html.contains("<li class=\"timeline-row"));
    }

    #[tokio::test]
    async fn the_rust_panel_renders_the_facts_the_html_page_shows() {
        let mut fixture = fixture_with_release(
            "panel-rust-page",
            None,
            Some("2.0.3"),
            Some("b1946ac92492d2347c6235b4d2611184"),
            Some(Channel::Stable),
        );
        fixture.config.port = 18_080;
        fixture.saved_state();
        let client = client();
        let server = PanelServer::start(fixture.app()).await;

        let (status, html) = get_text(&client, &format!("{}/panel", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);
        let token = panel_meta(&html).expect("GET /panel carries the panel token meta tag");
        assert_eq!(token.len(), 64, "the token is 32 bytes as hex: {token}");

        for fact in [
            "2.0.3",
            "stable",
            "b1946ac92492d2347c6235b4d2611184",
            "http://127.0.0.1:18080/mcp",
            "Connect a client",
            "Console",
            "Diagnostics",
            "Recent events",
            "schema",
            "Machine · Runtime</p><p class=\"value\">Running</p>",
            "<title>Summrise — this machine</title>",
        ] {
            assert!(
                html.contains(fact),
                "{fact:?} is missing from /panel: {html}"
            );
        }
        let build = html
            .split_once(r#"id="build""#)
            .expect("the build section")
            .1
            .split_once("</dl>")
            .expect("the build section closes")
            .0;
        assert!(
            build.contains("stable")
                && build.contains("b1946ac92492d2347c6235b4d2611184")
                && !build.contains("pid "),
            "the build section reads as plain language: {build}"
        );
        // The command is PowerShell on Windows and a shell on Linux; the test asks the same
        // function the page asked instead of assuming the separator (this assertion is why the
        // Windows job was red while every Linux suite passed).
        let (token_file, command) = panel::token_facts(&fixture.config.data.display().to_string());
        assert!(
            html.contains(&command.replace('"', "&quot;")),
            "the read command names the token file ({command}): {html}"
        );
        assert!(
            html.contains(&token_file),
            "the token path is printed: {html}"
        );
        assert!(html.contains(r#"action="/panel/enroll""#));
        assert!(html.contains(r#"name="panel_token""#));

        // A live session is read from the same registry `/api/terminal` reads, and the page is
        // rendered at request time rather than cached: one created after the first GET shows up.
        let response = client
            .post(format!("{}/api/terminal/create", server.base_url))
            .header("x-summrise-panel", &token)
            .header("content-type", "application/json")
            .body(json!({ "kind": "pty" }).to_string())
            .send()
            .await
            .expect("the device answers");
        assert_eq!(response.status(), StatusCode::OK);
        let created: Value =
            serde_json::from_str(&response.text().await.expect("the create answer is text"))
                .expect("the create answer is JSON");
        let id = created["id"].as_str().expect("a session id").to_owned();

        let (status, html) = get_text(&client, &format!("{}/panel", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);
        let start = html
            .find("id=\"terminal-sessions\"")
            .expect("the sessions list");
        // The card's own close, not a later card's title: the page's card order is the panel's to
        // decide, and the session list only has to be inside the Terminal card.
        let end = start
            + html[start..]
                .find("</section>")
                .expect("the terminal card closes");
        let sessions = &html[start..end];
        assert!(
            sessions.contains(&id) && sessions.contains("pty"),
            "the live session is in its section: {sessions}"
        );

        let _ = client
            .post(format!("{}/api/terminal/{id}/close", server.base_url))
            .header("x-summrise-panel", &token)
            .send()
            .await;
    }

    #[tokio::test]
    async fn the_rust_panel_refuses_a_non_loopback_peer() {
        let fixture = fixture("panel-rust-non-loopback", None);
        let app = fixture.app();
        let remote = SocketAddr::from(([203, 0, 113, 10], 40_123));

        let mut request = get("/panel", None);
        request.extensions_mut().insert(ConnectInfo(remote));
        let (status, answer) = send(app.clone(), request).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(
            answer,
            json!({ "error": "loopback_only" }),
            "the rendered page carries the token, so a remote peer gets no page"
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
        let (status, html) = get_text(&client, &format!("{}/panel", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);
        let token = panel_meta(&html).expect("the form carries this boot's token");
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
            Some("/panel?enrolled=1")
        );
        assert_eq!(console.requests().len(), 1, "the real enrollment ran");

        let (status, page) =
            get_text(&client, &format!("{}/panel?enrolled=1", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(page.contains(r#"class="enroll-status ok""#));
        assert!(page.contains("Enrolled."));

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
            Some("/panel?error=token_conflict")
        );

        let (status, page) = get_text(
            &client,
            &format!("{}/panel?error=token_conflict", server.base_url),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(page.contains(r#"class="enroll-status error""#));
        assert!(page.contains("Enrolment failed (token_conflict)"));
        assert!(page.contains("a console token already exists"));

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
            Some("/panel?enrolled=1"),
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
            Some("/panel?error=usage")
        );
        assert_eq!(
            console.requests().len(),
            2,
            "an incomplete form never reaches the console"
        );
    }

    #[test]
    fn a_checkbox_is_true_when_present_and_false_when_absent() {
        assert!(!checked(None));
        assert!(!checked(Some("")));
        assert!(!checked(Some("0")));
        assert!(!checked(Some("false")));
        assert!(checked(Some("on")));
        assert!(checked(Some("1")));
    }

    #[tokio::test]
    async fn the_panel_serves_its_own_terminal_assets() {
        // The terminal is xterm now, embedded in this binary; a build without the assets is a page
        // whose terminal never opens. These are the page's embedded script and sheet routes.
        let fixture = fixture("panel-assets", None);
        for (path, content_type, marker) in [
            (
                "/panel/xterm.js",
                "text/javascript; charset=utf-8",
                "Terminal",
            ),
            (
                "/panel/addon-fit.js",
                "text/javascript; charset=utf-8",
                "FitAddon",
            ),
            ("/panel/xterm.css", "text/css; charset=utf-8", "xterm"),
            (
                "/panel/panel-terminal.js",
                "text/javascript; charset=utf-8",
                "term-host",
            ),
            (
                "/panel/panel-workspace.js",
                "text/javascript; charset=utf-8",
                "browser-targets",
            ),
        ] {
            let response = fixture
                .app()
                .oneshot(
                    Request::builder()
                        .uri(path)
                        .body(Body::empty())
                        .expect("a request"),
                )
                .await
                .expect("the asset answers");
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            assert_eq!(
                response
                    .headers()
                    .get(header::CONTENT_TYPE)
                    .and_then(|value| value.to_str().ok()),
                Some(content_type),
                "{path}"
            );
            let body = axum::body::to_bytes(response.into_body(), 8 << 20)
                .await
                .expect("a body");
            assert!(
                body.windows(marker.len())
                    .any(|window| window == marker.as_bytes()),
                "{path} carries its marker"
            );
        }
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

    #[test]
    fn ops_stream_opens_only_on_the_literal_on_and_e6_is_closed() {
        assert!(ops_stream_from(Some("on")));
        for value in [
            None,
            Some(""),
            Some("off"),
            Some("OFF"),
            Some("shadow"),
            Some("1"),
            Some("local"),
            Some("relay"),
            Some(" ON "),
            Some("ON"),
        ] {
            assert!(!ops_stream_from(value), "{value:?} must keep legacy bytes");
        }
        assert_eq!(OpsStreamMode::parse(Some("on")), OpsStreamMode::On);
        assert_eq!(OpsStreamMode::parse(Some("local")), OpsStreamMode::Local);
        assert_eq!(OpsStreamMode::parse(Some("relay")), OpsStreamMode::Relay);
        for value in [
            None,
            Some(""),
            Some("off"),
            Some("OFF"),
            Some("shadow"),
            Some("1"),
            Some(" ON "),
            Some("ON"),
        ] {
            assert_eq!(
                OpsStreamMode::parse(value),
                OpsStreamMode::Off,
                "{value:?} must be off"
            );
        }
        let (code, label) = activity::EMPTY_STATE_KEYS[5];
        assert_eq!(format!("{code}-{label}"), "E6-no-managed-chrome");
    }

    /// The reconciliation default: `local` mounts the ops workspace on the web side, but the
    /// device's additive wire keys stay literal-`on` only. A `local` answer must be the exact
    /// pre-M0 byte string even when the audit rows carry every additive key.
    #[test]
    fn local_does_not_add_wire_keys() {
        let at = 1_761_566_401_000;
        let traced = [
            call_begin(1, at, "runs.exec", Some("echo one")),
            call_end(1, at + 100, true, Some("run-1")),
        ];
        let mut stamped = traced.clone();
        stamped[0]["run"] = json!("device-1:panel:1:1");
        stamped[0]["call"] = json!("call-1");
        stamped[0]["txn"] = json!("txn-1");
        stamped[0]["token_id"] = json!("token-1");
        let page = |lines: &[Value]| {
            let rows = activity::rows(lines, at + 500, 7);
            activity::page_of(&rows, None, 50, 7, false)
        };
        let legacy_text =
            serde_json::to_string(&page(&traced)).expect("the pre-M0 serializer's bytes");
        let local_text = ops_wire_json(&page(&stamped), ops_stream_from(Some("local")));
        assert_eq!(local_text, legacy_text, "local adds no wire key");
        let local: Value = serde_json::from_str(&local_text).expect("local is JSON");
        for key in OPS_ROW_KEYS {
            assert!(local["rows"][0].get(key).is_none(), "local hides {key}");
        }
        let mode = OpsStreamMode::parse(Some("local"));
        assert!(mode.opens_frames(), "local opens the frame plane");
        assert!(!mode.opens_wire_keys(), "local never opens wire keys");
    }

    /// The four keys T1 added; with the gate off they must be absent from every row.
    const OPS_ROW_KEYS: [&str; 4] = ["run", "call", "txn", "actor"];

    #[test]
    fn the_off_projection_removes_only_the_four_additive_row_keys() {
        let at = 1_761_566_401_000;
        let traced = [
            call_begin(1, at, "runs.exec", Some("echo one")),
            call_end(1, at + 100, true, Some("run-1")),
        ];
        let mut stamped = traced.clone();
        stamped[0]["run"] = json!("device-1:panel:1:1");
        stamped[0]["call"] = json!("call-1");
        stamped[0]["txn"] = json!("txn-1");
        stamped[0]["token_id"] = json!("token-1");

        let page = |lines: &[Value]| {
            let rows = activity::rows(lines, at + 500, 7);
            activity::page_of(&rows, None, 50, 7, false)
        };
        let on_text = ops_wire_json(&page(&stamped), true);
        let on: Value = serde_json::from_str(&on_text).expect("on is JSON");
        let row = &on["rows"][0];
        assert_eq!(row["run"], json!("device-1:panel:1:1"));
        assert_eq!(row["call"], json!("call-1"));
        assert_eq!(row["txn"], json!("txn-1"));
        assert_eq!(row["actor"]["token_id"], json!("token-1"));

        let off_text = ops_wire_json(&page(&stamped), false);
        let off: Value = serde_json::from_str(&off_text).expect("off is JSON");
        let off_row = &off["rows"][0];
        for key in OPS_ROW_KEYS {
            assert!(off_row.get(key).is_none(), "off removes {key}: {off}");
        }
        // The exact pre-M0 bytes, not just the same JSON with sorted keys: a legacy line of the
        // same call projects identically with the gate either way, and the off projection of the
        // traced line equals those bytes.
        let legacy_text = ops_wire_json(&page(&traced), true);
        assert_eq!(
            off_text, legacy_text,
            "off is byte-identical to the legacy answer"
        );
        assert_eq!(
            ops_wire_json(&page(&traced), false),
            legacy_text,
            "a legacy line is unaffected by the gate"
        );
        assert_eq!(
            legacy_text,
            serde_json::to_string(&page(&traced)).expect("the old serializer"),
            "the projection keeps the old serializer's field order"
        );
    }

    #[tokio::test]
    async fn the_activity_route_stays_bounded_and_resumes_at_its_cursor() {
        let _guard = OPS_ENV_LOCK.lock().await;
        let _env = OpsEnvGuard;
        std::env::set_var("SUMMRISE_OPS_STREAM", "on");

        let fixture = fixture("ops-activity-bounded", None);
        let at = 1_761_566_401_000;
        let mut lines = Vec::new();
        for id in 1..=3 {
            let mut begin = call_begin(id, at + id * 1_000, "runs.exec", Some("echo"));
            begin["call"] = json!(format!("call-{id}"));
            begin["txn"] = json!("txn-1");
            lines.push(begin);
            lines.push(call_end(id, at + id * 1_000 + 100, true, None));
        }
        write_audit(&fixture, &lines);
        let client = client();
        let server = PanelServer::start(fixture.app()).await;
        let token = served_token(&client, &server).await;
        let (status, _html) = get_text(&client, &format!("{}/activity", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);
        // The Overview IA dropped the page's `data-boot`; the router's own boot is the cursor id.
        let boot = test_boot().to_string();
        let cursor = |seq: u64| format!("{boot}.{seq}");

        let (status, first) =
            activity_answer(&client, &server.base_url, &token, &cursor(0), 2).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            first["rows"].as_array().map(Vec::len),
            Some(2),
            "limit bounds new begins"
        );
        assert_eq!(first["more"], true);
        assert_eq!(first["rows"][0]["call"], json!("call-1"));
        assert_eq!(first["rows"][0]["txn"], json!("txn-1"));
        let next = first["next"].as_u64().expect("the page carries a cursor");

        let (status, second) =
            activity_answer(&client, &server.base_url, &token, &cursor(next), 2).await;
        assert_eq!(status, StatusCode::OK);
        let rows = second["rows"].as_array().expect("the resume carries rows");
        assert!(
            rows.iter().any(|row| row["call"] == json!("call-3")),
            "the third begin follows the cursor: {second}"
        );
        assert_eq!(
            rows.last().map(|row| row["call"].clone()),
            Some(json!("call-3"))
        );
        assert_eq!(second["more"], false);

        // A limit beyond the 200 cap is clamped, not refused; a cursor from another boot is a
        // fresh newest-window read, not an empty answer.
        let (status, capped) =
            activity_answer(&client, &server.base_url, &token, &cursor(0), 10_000).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            capped["rows"].as_array().expect("rows").len() <= activity::MAX_ROWS,
            "the 200-row cap holds"
        );
        let stale_boot = boot.parse::<u64>().expect("a decimal boot id") + 1;
        let (status, stale) = activity_answer(
            &client,
            &server.base_url,
            &token,
            &format!("{stale_boot}.0"),
            2,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(!stale["rows"].as_array().expect("rows").is_empty());
    }

    #[tokio::test]
    async fn the_journal_read_seam_is_bounded_pages_and_stays_backward_compatible() {
        let _guard = OPS_ENV_LOCK.lock().await;
        let fixture = fixture("ops-journal-read", None);
        let bus = Arc::new(
            summrise_bus::Bus::open(fixture.config.data.join("journal"))
                .expect("the journal opens"),
        );
        for (kind, call) in [
            ("call.started", Some("call-1")),
            ("call.finished", Some("call-1")),
        ] {
            bus.publish_traced(
                summrise_bus::Plane::Control,
                kind,
                None,
                call,
                json!({ "tool": "runs.exec", "door": "console", "ok": true }),
            )
            .expect("the journal row is published");
        }
        bus.publish("device.started", json!({ "port": 18_080 }))
            .expect("a third, untraced row is published");

        let client = client();
        let server = PanelServer::start(fixture.app_with_bus(Some(Arc::clone(&bus)))).await;
        let token = served_token(&client, &server).await;
        let url = |query: &str| format!("{}/journal/read{query}", server.base_url);

        // Off (the default): the capability's window document is relayed unchanged.
        let response = client
            .get(url("?limit=2"))
            .header("x-summrise-panel", &token)
            .send()
            .await
            .expect("the seam answers");
        assert_eq!(response.status(), StatusCode::OK);
        let first: Value = serde_json::from_str(&response.text().await.unwrap()).unwrap();
        assert_eq!(first["journal"], true);
        assert_eq!(first["rows"].as_array().map(Vec::len), Some(2));
        assert_eq!(first["more"], true);
        assert!(first["rows"][0].get("call").is_none(), "off adds no field");
        assert!(first["oldest_seq"].as_u64().is_some_and(|seq| seq >= 1));

        let before = first["rows"][1]["seq"].as_u64().expect("a row has a seq");
        let response = client
            .get(url(&format!("?before={before}&limit=2")))
            .header("x-summrise-panel", &token)
            .send()
            .await
            .expect("the older page answers");
        let older_status = response.status();
        let older: Value = serde_json::from_str(&response.text().await.unwrap()).unwrap();
        assert_eq!(older_status, StatusCode::OK);
        assert!(
            older["rows"]
                .as_array()
                .expect("rows")
                .iter()
                .all(|row| row["seq"].as_u64() < Some(before)),
            "before is an exclusive cursor"
        );

        for query in ["?limit=0", "?limit=201", "?before=0", "?before=abc"] {
            let response = client
                .get(url(query))
                .header("x-summrise-panel", &token)
                .send()
                .await
                .expect("the refusal answers");
            let status = response.status();
            let text = response.text().await.unwrap();
            assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {text}");
            let error: Value = serde_json::from_str(&text).expect("the refusal is JSON");
            assert!(error.get("error").is_some(), "{query}: {text}");
        }

        // On: the canonical `call` key is projected from the row's own trace, additively.
        std::env::set_var("SUMMRISE_OPS_STREAM", "on");
        let _env = OpsEnvGuard;
        let response = client
            .get(url("?limit=2"))
            .header("x-summrise-panel", &token)
            .send()
            .await
            .expect("the seam answers");
        let on: Value = serde_json::from_str(&response.text().await.unwrap()).unwrap();
        assert_eq!(on["rows"][0]["call"], on["rows"][0]["trace"]);
        assert_eq!(on["rows"][0]["type"], first["rows"][0]["type"]);
    }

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

    /// The off-path invariant, at the route boundary: every off-class flag value returns the same
    /// byte string as an unset flag, and no additive key appears even when the audit carries one.
    #[tokio::test]
    async fn legacy_activity_bytes_are_unchanged_when_the_flag_is_off() {
        let _guard = OPS_ENV_LOCK.lock().await;
        let _env = OpsEnvGuard;
        let client = client();
        let at = 1_761_566_401_000;
        let mut stamped = call_begin(1, at, "runs.exec", Some("echo one"));
        stamped["run"] = json!("device-1:panel:1:1");
        stamped["call"] = json!("call-1");
        stamped["txn"] = json!("txn-1");
        stamped["token_id"] = json!("token-1");

        let answer = |idx: usize, value: Option<&str>| {
            let value = value.map(str::to_owned);
            let stamped = stamped.clone();
            let client = client.clone();
            async move {
                match value.as_deref() {
                    Some(value) => std::env::set_var("SUMMRISE_OPS_STREAM", value),
                    None => std::env::remove_var("SUMMRISE_OPS_STREAM"),
                }
                let label = format!("ops-legacy-bytes-{idx}");
                let fixture = fixture(&label, None);
                write_audit(&fixture, &[stamped, call_end(1, at + 100, true, None)]);
                let server = PanelServer::start(fixture.app()).await;
                let token = served_token(&client, &server).await;
                let response = client
                    .get(format!("{}/api/activity?limit=50", server.base_url))
                    .header("x-summrise-panel", &token)
                    .send()
                    .await
                    .expect("the activity route answers");
                assert_eq!(response.status(), StatusCode::OK);
                response.text().await.expect("the answer is text")
            }
        };

        let baseline = answer(0, None).await;
        let baseline_json: Value = serde_json::from_str(&baseline).expect("baseline is JSON");
        for key in OPS_ROW_KEYS {
            assert!(
                baseline_json["rows"][0].get(key).is_none(),
                "unset hides {key}"
            );
        }
        for (idx, value) in ["off", "OFF", "shadow", "", "local", "relay", "ON", "bogus"]
            .into_iter()
            .enumerate()
        {
            let text = answer(idx + 1, Some(value)).await;
            assert_eq!(text, baseline, "{value:?} must return the legacy bytes");
        }
    }
}

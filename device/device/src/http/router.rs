//! The API router assembly: every panel, MCP and public door mounted on one axum router.
//!
//! [`router_with_browser`] is the single place the routes are listed; [`router_with`] adds the
//! default dependencies, [`router_with_limits`] shortens the terminal bounds for in-process tests,
//! and [`router`] is the test-only entry with no console or mesh slot to fill.

use super::*;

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
pub(super) fn router_with(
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
pub(super) fn router_with_browser(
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
        bootstrap_tickets: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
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
        // The device's own panel page routes. The root flip (panel-retirement S3) is applied
        // after `with_state` below: with the console page enabled (the default) `/` serves the
        // React local page via the merged static router; only the kill-switch values keep
        // `local_panel` at `/`. `/panel` keeps serving this document until the retirement
        // slice (S4) removes it.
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
        // S0/B5 bootstrap for the device-local React page (panel-retirement design §3): a
        // loopback + allowlisted-Host caller mints a single-use, short-TTL ticket here and
        // redeems it once for this boot's panel token. The static page bytes carry no secret;
        // the ticket store lives in AppState and is never logged or persisted.
        .route("/api/panel/bootstrap", get(panel_bootstrap_ticket))
        .route("/api/panel/bootstrap/redeem", post(panel_bootstrap_redeem))
        // The AI workspace's bounded JSON projection: loopback plus this boot's panel token.
        .route("/api/panel/workspace", get(panel_workspace_api))
        // The Operations pane's bounded read: the same session-isolated projection, narrowed to the
        // Task 4 operation families. Loopback and this boot's panel token, like the workspace read.
        .route("/api/panel/ops", get(panel_ops_api))
        // The Files pane's read-only listing: one workspace root, relative paths only, and entries
        // as names/kinds/lengths — no bytes, no shared root and no host path.
        .route("/api/panel/files", get(panel_files::panel_files_api))
        // The Files pane's read-only, byte-bounded preview of one UTF-8 file. Same loopback/token
        // gate and one workspace root, but it returns a first-bytes window, never a directory page.
        .route(
            "/api/panel/files/preview",
            get(panel_files::panel_files_preview_api),
        )
        // The Files pane's read-only, bounded before/after diff of one file, attributed to a work
        // session. Same loopback/token gate and one workspace root; a different session gets the
        // same no-baseline refusal as one with no entry at all.
        .route(
            "/api/panel/files/diff",
            get(panel_files::panel_files_diff_api),
        )
        // The panel's Browser controls share the MCP service's registry. Reads may poll; only the
        // four operator actions enter the audit, and none of these routes exposes arbitrary CDP.
        .route("/api/panel/browser", get(panel_browser::panel_browser))
        .route(
            "/api/panel/browser/open",
            post(panel_browser::panel_browser_open),
        )
        .route(
            "/api/panel/browser/navigate",
            post(panel_browser::panel_browser_navigate),
        )
        .route(
            "/api/panel/browser/close",
            post(panel_browser::panel_browser_close),
        )
        .route(
            "/api/panel/browser/stop",
            post(panel_browser::panel_browser_stop),
        )
        .route(
            "/api/panel/browser/cast",
            get(panel_browser::panel_browser_cast),
        )
        .route(
            "/api/panel/browser/screenshot",
            get(panel_browser::panel_browser_screenshot),
        )
        .route(
            "/api/panel/browser/cast/stop",
            post(panel_browser::panel_browser_cast_stop),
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
        .merge(mcp);
    // The root route is decided here, before `with_state`: kill-switch values keep the panel
    // document at `/` (registered in this chain's state type); the default merges the React
    // static router at the root below.
    let app = if device_console_page_enabled() {
        app
    } else {
        app.route("/", get(local_panel))
    }
    .with_state(state);

    // C1 (L3033), inverted by panel-retirement S1 and root-flipped by S3: the device-hosted
    // console page is on by default; `SUMMRISE_DEVICE_CONSOLE_PAGE=0` (or `off`) is the
    // one-release kill-switch. On: the static router merges at the root (so `/` serves the
    // React local page) and also nests at `/console-app` as the transition alias — the nest's
    // inner `/` answers the bare prefix, so the trailing slash redirects to it. Off: nothing
    // here is constructed, `/` serves `local_panel` again, and the route table above plus that
    // one route is the whole surface, byte for byte.
    let app = if device_console_page_enabled() {
        let page = Arc::new(summrise_console_page::StaticPage::new(
            &config.release().version,
            "",
        ));
        app.merge(summrise_console_page::static_router(Arc::clone(&page)))
            .nest("/console-app", summrise_console_page::static_router(page))
            .route(
                "/console-app/",
                get(|| async { Redirect::permanent("/console-app") }),
            )
    } else {
        app
    };

    (app, browser, txns, runs)
}

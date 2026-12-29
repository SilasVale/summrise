//! The API router assembly: every panel, MCP and public door mounted on one axum router.
//!
//! [`router_with_browser`] is the single place the routes are listed; [`router_with`] adds the
//! default dependencies, [`router_with_limits`] shortens the terminal bounds for in-process tests,
//! and [`router`] is the test-only entry with no mesh slot to fill.

use super::access;
use super::operator;
use super::*;

/// Build the API's router. Test-only: production always has a mesh slot to fill.
#[cfg(test)]
pub(crate) fn router(config: &Config, store: Store) -> Router {
    router_with(
        config,
        store,
        terminal::Limits::default(),
        None,
        None,
        restart::none(),
        Arc::new(PluginHost::load(&config.data)),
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
    // The fixture opens this boot's journal so `/events` (the page's presence channel) and the
    // event-driven assertions in the MCP tests are live rather than `503 closed_unavailable`.
    let bus = Arc::new(
        summrise_bus::Bus::open(config.data.join("journal")).expect("the fixture journal opens"),
    );
    let (app, browser, _txns, _runs, _server) = router_with(
        config,
        store,
        limits,
        None,
        None,
        restart::none(),
        Arc::new(PluginHost::load(&config.data)),
        Some(bus),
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
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn router_with(
    config: &Config,
    store: Store,
    limits: terminal::Limits,
    mesh: Option<crate::mesh::MeshLink>,
    helper: Option<Arc<helper::Helper>>,
    restart: restart::Hook,
    plugins: Arc<PluginHost>,
    bus: Option<Arc<summrise_bus::Bus>>,
    txn_boot: &str,
) -> (
    Router,
    Arc<browser::BrowserRegistry>,
    Arc<crate::txns::TxnRegistry>,
    Arc<capabilities::runs::Runs>,
    Arc<crate::mcp::DeviceServer>,
) {
    router_with_browser(
        config, store, limits, mesh, helper, restart, plugins, bus, txn_boot, None, None, None,
    )
}

/// The same router with an optional explicit Browser registry. Production always passes `None`;
/// tests use a headless-only registry pinned to a fixture executable. A test may also inject
/// baseline/principal fixtures the same way; production always passes `None`.
#[allow(clippy::too_many_arguments)]
pub(super) fn router_with_browser(
    config: &Config,
    store: Store,
    limits: terminal::Limits,
    mesh: Option<crate::mesh::MeshLink>,
    helper: Option<Arc<helper::Helper>>,
    restart: restart::Hook,
    plugins: Arc<PluginHost>,
    bus: Option<Arc<summrise_bus::Bus>>,
    txn_boot: &str,
    browser_override: Option<Arc<browser::BrowserRegistry>>,
    baselines_override: Option<Arc<Baselines>>,
    mesh_dial: Option<crate::mesh::DialSlot>,
) -> (
    Router,
    Arc<browser::BrowserRegistry>,
    Arc<crate::txns::TxnRegistry>,
    Arc<capabilities::runs::Runs>,
    Arc<crate::mcp::DeviceServer>,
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
    // The group client dials the group host on the same serving session the entry target
    // forwarder uses; keep one clone before the slot moves into the MCP service.
    let group_dial = mesh_dial.clone().unwrap_or_default();
    let (mcp_service, terminal, browser, txns, runs, server) =
        crate::mcp::service_with_terminal_and_baselines(
            config,
            limits,
            audit.clone(),
            mesh,
            restart.clone(),
            plugins,
            bus.clone(),
            txn_boot,
            Arc::clone(&baselines),
            nonces.clone(),
            principal_replay.clone(),
            mesh_dial.unwrap_or_default(),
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
        token: Arc::new(std::sync::Mutex::new(load_token(&config.token_file))),
        token_file: config.token_file.clone(),
        store,
        release: config.release(),
        helper,
        data: config.data.clone(),
        files_root: config.files_root.clone(),
        port: config.port,
        role: config.role.role,
        hub_origin: config
            .hub_origin
            .as_deref()
            .map(|url| url.trim_end_matches('/').to_owned()),
        // This process's id, fixed for the life of the router: a transcript cursor names it so a
        // cursor from another boot cannot address rows in this boot's numbering.
        boot,
        audit,
        calls: server.recent_calls(),
        operator: server.operator().clone(),
        server: Arc::clone(&server),
        supervised: config.supervised,
        restart,
        terminal,
        browser: Arc::clone(&browser),
        txns: Arc::clone(&txns),
        runs: Arc::clone(&runs),
        observe: Arc::new(crate::observe::ObservationHub::new()),
        baselines,
        bus,
        group_dial,
    };
    // The process-level mesh/shutdown hooks (group `observe.follow`, `observe.tasks`, device
    // shutdown) read the observation dependencies through this handle; in production one device
    // process builds one router.
    let observe_deps = Arc::new(crate::observe::ObserveDeps {
        device_id: state.operator.device_id().to_owned(),
        audit: state.audit.clone(),
        bus: state.bus.clone(),
        txns: state.txns.clone(),
        terminal: state.terminal.clone(),
        browser: state.browser.clone(),
        operator: state.operator.clone(),
        runs: state.runs.clone(),
        hub: state.observe.clone(),
    });
    crate::observe::install_deps(Arc::clone(&observe_deps));
    #[cfg(test)]
    PANEL_TEST_OBSERVE.with(|slot| *slot.borrow_mut() = Some(observe_deps));

    // `/mcp` is the same secret as `/api/state`: the gate runs before the MCP service sees the
    // request, so an unauthenticated caller cannot even start a handshake. The body limit is inside
    // the token gate (layers wrap in reverse order of their addition), so an unauthorized caller is
    // refused before its body is collected.
    let mcp = Router::new()
        .route_service("/mcp", mcp_service)
        .route_layer(middleware::from_fn(crate::mcp::limit_request_body))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            require_install_token,
        ));

    // The browser/local-runtime routes: the page's own calls. The local gate's same-origin layer
    // runs before every handler; the per-handler loopback checks remain defense in depth. No
    // panel token and no principal sign-in exist on the local entry: the loopback listener and
    // the local-workspace trust boundary are the proof.
    //
    // S3b: `/events` on the local entry is the same engine as the hub entry, self-only. Its
    // viewer cap is this listener's own 16 tabs (the hub entry's cap covers its own listener;
    // a browser tab reaches one or the other).
    let events_caps = Arc::new(crate::entry::stream::ViewerCaps::new(
        crate::entry::stream::MAX_VIEWERS_TOTAL,
    ));
    let browser_routes = Router::new()
        // The local page's task reads: bounded task summaries and one task's status + recent
        // call cards (same task store the Task API writes; loopback + local browser gate).
        .route("/api/local/tasks", get(local_tasks))
        .route("/api/local/tasks/:id", get(local_task_detail))
        // Access: the known AI credentials, the pinned core/full profile tables and the
        // per-credential tools profile switch. Local page only (loopback + same-origin); no
        // group route mirrors them and no AI tool reaches them.
        .route("/api/local/clients", get(access::list_clients))
        .route(
            "/api/local/clients/profile",
            post(access::set_client_profile),
        )
        // The page's explicit "copy the complete DSH MCP configuration" action (local install
        // token, so the operator does not hand-fill endpoint + bearer). Local page only.
        .route("/api/local/connect", post(local_connect))
        // The page's install-token disconnect: rotate this machine's local credential so every
        // `/mcp` client using the old value loses access on its next request. Local page only;
        // no token plaintext is returned (the page can get the new one only by reconnecting).
        .route(
            "/api/local/install-token/rotate",
            post(rotate_install_token),
        )
        // The launcher's previous version read and the supported "restore previous version"
        // action. Both are local page only; the launcher owns the pointer transaction.
        .route("/api/local/update", get(local_update_state))
        .route("/api/local/update/rollback", post(local_rollback))
        // Approvals: the device-local policy, the pending/recent lists and the page's single-use
        // decision (`allow_once`/`deny`). The AI can never reach these routes.
        .route("/api/local/approvals", get(operator::list_approvals))
        .route(
            "/api/local/approvals/policy",
            get(operator::get_approval_policy).post(operator::post_approval_policy),
        )
        .route(
            "/api/local/approvals/:id/decision",
            post(operator::decide_approval),
        )
        // Operator control: one bounded snapshot and the pause/cancel/takeover/handback/end
        // actions. All are loopback + same-origin local-page routes; no group route mirrors them.
        .route("/api/local/operator", get(operator::operator_snapshot))
        .route("/api/local/operator/pause", post(operator::operator_pause))
        // Break-glass stop: pause all AI work, cancel pending approvals and every in-flight call.
        .route("/api/local/operator/stop", post(operator::operator_stop))
        .route(
            "/api/local/operator/calls/:trace/cancel",
            post(operator::operator_cancel_call),
        )
        // Clear ended release/acceptance probe tasks from this boot's retained task list (the
        // tasks the page shows); operator work and running tasks are never touched.
        .route(
            "/api/local/operator/tasks/clear-tests",
            post(operator::operator_clear_test_tasks),
        )
        .route(
            "/api/local/operator/tasks/:id/takeover",
            post(operator::operator_takeover),
        )
        .route(
            "/api/local/operator/tasks/:id/handback",
            post(operator::operator_handback),
        )
        .route(
            "/api/local/operator/tasks/:id/end",
            post(operator::operator_end),
        )
        // Read-only observation: source-driven SSE frames for one task (and optional session),
        // loopback + same-origin local page only. No input/decision/control route exists here.
        .route("/api/local/observe", get(local_observe))
        // This boot's journal window (local scope: this device's rows only).
        .route("/journal/read", get(journal_read_api))
        // The live activity journal, self scope (S3b): SSE in the page's preserved wire.
        .route(
            "/events",
            get(
                move |state: axum::extract::State<AppState>, request: axum::extract::Request| {
                    let caps = Arc::clone(&events_caps);
                    async move { events_local::events_local_stream(state, request, caps).await }
                },
            ),
        )
        // The page's manual update check: a same-origin form POST; it writes a request file the
        // scheduler consumes and does not contact the mirror itself.
        .route("/api/panel/update", post(panel_update))
        .route("/api/panel", get(panel_snapshot))
        // The AI workspace's bounded JSON projection.
        .route("/api/panel/workspace", get(panel_workspace_api))
        // The Operations pane's bounded read: the session-isolated projection narrowed to the
        // Task 4 operation families (not the retired Ops workspace tree).
        .route("/api/panel/ops", get(panel_ops_api))
        // The Files pane's read-only listing/preview/diff: one workspace root, relative paths,
        // bounded bytes, no shared root and no host path.
        .route("/api/panel/files", get(panel_files::panel_files_api))
        .route(
            "/api/panel/files/preview",
            get(panel_files::panel_files_preview_api),
        )
        .route(
            "/api/panel/files/diff",
            get(panel_files::panel_files_diff_api),
        )
        // The panel's Browser controls share the MCP service's registry; none exposes CDP.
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
        // Working transaction details for the operator at this machine.
        .route("/api/panel/txns", get(panel_txns))
        // The explicit Owner recovery action: local gate + audit before end.
        .route("/api/panel/txns/:id/abort", post(panel_txn_abort))
        // End the selected Session's working record without closing its live resources.
        .route("/api/panel/session/:id/end", post(panel_session_end))
        // One run's facts for the transcript's expand.
        .route("/api/runs/:id", get(panel_run))
        // The live terminal sessions and their operator operations, the same registry the MCP
        // `terminal.*` tools use; no console sign-in is involved.
        .route("/api/terminal", get(panel_terminal))
        .route("/api/terminal/create", post(panel_terminal_create))
        .route("/api/terminal/:id/write", post(panel_terminal_write))
        .route("/api/terminal/:id/read", get(panel_terminal_read))
        .route("/api/terminal/:id/close", post(panel_terminal_close))
        .route("/api/terminal/:id/resize", post(panel_terminal_resize));
    // The local page's raw JSON-RPC door: the same frame router `/mcp` speaks to, mounted under
    // the page's same-origin browser gate instead of the install token. The body limit is inside
    // the browser gate (as `/mcp`'s is inside its token gate), so a cross-origin or remote caller
    // is refused before its body is collected.
    let local_mcp_server = Arc::clone(&server);
    let local_mcp = Router::new()
        .route(
            "/api/local/mcp",
            post(move |body: axum::body::Bytes| {
                let server = Arc::clone(&local_mcp_server);
                async move { local_mcp_call(server, body).await }
            }),
        )
        .route_layer(middleware::from_fn(crate::mcp::limit_request_body))
        .route_layer(axum::extract::DefaultBodyLimit::disable());
    // The local-first group proxy: the page's group reads and actions behind the same browser
    // gate as the page's own MCP door. `/api/group/mcp` carries a JSON-RPC request and gets the
    // same 8 MiB body bound as `/api/local/mcp`; the other routes take tiny JSON bodies.
    let group_mcp = Router::new()
        .route("/api/group/mcp", post(super::group::group_mcp))
        // Read-only group observation: the caller page's SSE bridge over the target's long-lived
        // `observe.follow` mesh stream and the bounded `observe.tasks` fallback read. No group
        // decide/pause/takeover/end route exists here.
        .route("/api/group/observe", get(group_observe))
        .route("/api/group/tasks", get(group_tasks))
        .route_layer(middleware::from_fn(crate::mcp::limit_request_body))
        .route_layer(axum::extract::DefaultBodyLimit::disable());
    let group_routes = Router::new()
        // Hostless membership/read/action routes (slice 2 page contract). Existing paths keep
        // their names and delegate to the legacy host handler when no hostless state/legacy
        // mode says otherwise; `/api/group/mcp` and `/api/group/audit` stay slice 3's.
        .route("/api/group/status", get(super::group_hostless::status))
        .route("/api/group/fleet", get(super::group_hostless::fleet))
        .route("/api/group/audit", get(super::group::group_audit))
        .route(
            "/api/group/tokens",
            get(super::group_hostless::tokens).post(super::group_hostless::token_create),
        )
        .route(
            "/api/group/tokens/:id",
            axum::routing::delete(super::group_hostless::token_revoke),
        )
        .route("/api/group/epoch", get(super::group_hostless::epoch))
        .route(
            "/api/group/epoch/bump",
            post(super::group_hostless::epoch_bump),
        )
        .route("/api/group/compact", post(super::group_hostless::compact))
        .route("/api/group/policy", post(super::group_hostless::policy))
        .route("/api/group/join", post(super::group_hostless::join))
        .route("/api/group/create", post(super::group_hostless::create))
        .route("/api/group/enroll", post(super::group_hostless::enroll))
        .route("/api/group/invite", post(super::group_hostless::invite))
        .route("/api/group/invites", get(super::group_hostless::invites))
        .route(
            "/api/group/invites/:id/revoke",
            post(super::group_hostless::revoke_invite),
        )
        .route("/api/group/promote", post(super::group_hostless::promote))
        .route("/api/group/accept", post(super::group_hostless::accept))
        .route("/api/group/pair", post(super::group_hostless::pair))
        .route(
            "/api/group/pair/redeem",
            post(super::group_hostless::pair_redeem),
        )
        .route("/api/group/rename", post(super::group_hostless::rename))
        .route("/api/group/leave", post(super::group_hostless::leave))
        .route(
            "/api/group/machines/:id/remove",
            post(super::group_hostless::machine_remove),
        )
        .route(
            "/api/group/proposals",
            get(super::group_hostless::proposals),
        )
        .route(
            "/api/group/proposals/import",
            post(super::group_hostless::import_proposal),
        )
        .route(
            "/api/group/proposals/export",
            post(super::group_hostless::export_proposal),
        )
        .route(
            "/api/group/proposals/:id/sign",
            post(super::group_hostless::sign_proposal),
        )
        .route(
            "/api/group/proposals/:id/withdraw",
            post(super::group_hostless::withdraw_proposal),
        )
        .route(
            "/api/group/proposals/:id/decline",
            post(super::group_hostless::decline_proposal),
        )
        .route("/api/group/recovery", get(super::group_hostless::recovery))
        .route(
            "/api/group/recovery/export",
            post(super::group_hostless::recovery_export),
        )
        .route(
            "/api/group/recovery/import",
            post(super::group_hostless::recovery_import),
        )
        .route(
            "/api/group/recovery/accept",
            post(super::group_hostless::recovery_accept),
        )
        .route("/api/group/sync", post(super::group_hostless::sync))
        .merge(group_mcp);
    let browser_routes = browser_routes
        .merge(local_mcp)
        .merge(group_routes)
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            super::gate::local_browser_gate,
        ));

    // Probes and programmatic doors. The outer loopback/Host layer covers them all; the
    // state-changing programmatic doors keep their own install-token gates (`/mcp`, `/api/state`,
    // `/api/authorize`, `/helper`) and are not browser routes, so no browser Origin is required.
    // `/session` and `/health` are the two scope/probe answers and need no credential: the scope
    // is the listener's, never a header's.
    let probes = Router::new()
        .route("/session", get(local_session))
        .route("/health", get(local_health))
        .route("/api/health", get(health))
        .route("/api/status", get(status))
        .route("/api/state", get(current_state))
        .route("/api/authorize", post(authorize_request))
        .route("/helper", post(register_helper))
        // The local fleet-token gateway: a programmatic door beside `/mcp` (loopback peer/Host
        // only, not the browser same-origin gate, not the install-token gate). It forwards the
        // request over the group RPC `mcp` op with the fleet token; the host validates it.
        .route("/mcp/all", post(super::group::gateway_mcp_all))
        .merge(mcp);
    let app = browser_routes.merge(probes).with_state(state.clone());
    // The presence heartbeat runs while this machine has a group (or runs the host); it is a
    // background no-op otherwise and never blocks or feeds the local machine tabs.
    super::group_client::spawn_heartbeat(&state);

    // The embedded local page at the root. The `/console-app` alias and the S4 kill-switch are
    // gone: the local entry is one page at `/`.
    let page = Arc::new(summrise_console_page::StaticPage::new(
        &config.release().version,
    ));
    let app = app.merge(summrise_console_page::static_router(page));

    // Any other path is the closed local answer: the local entry mounts its own closed route
    // table and never reaches a hub control/fleet/target/forward path (404, no state change, no
    // mesh dial).
    let app = app.fallback(local_not_found);

    // The outer local gate: loopback peer and loopback Host on every route and the fallback.
    let app = app.layer(middleware::from_fn_with_state(
        state,
        super::gate::local_entry_gate,
    ));

    (app, browser, txns, runs, server)
}

/// Test-only compatibility layer for route and handler suites: insert the local gate's loopback
/// peer, loopback `Host` and same-origin fetch metadata when the request omitted them, so a
/// handler test keeps exercising its subject. Explicit values (a remote peer, a foreign `Host`,
/// a cross-site `Origin`/`Sec-Fetch-Site`) are preserved untouched, so the local-gate tests
/// still prove every refusal through the unwrapped router.
#[cfg(test)]
pub(crate) fn test_gate_compat(app: Router) -> Router {
    use axum::http::{header, HeaderValue, Method};
    use axum::middleware;

    app.layer(middleware::from_fn(
        |mut request: axum::extract::Request, next: middleware::Next| async move {
            if request
                .extensions()
                .get::<axum::extract::ConnectInfo<SocketAddr>>()
                .is_none()
            {
                request
                    .extensions_mut()
                    .insert(axum::extract::ConnectInfo(SocketAddr::from((
                        [127, 0, 0, 1],
                        12345,
                    ))));
            }
            let state_changing = matches!(
                *request.method(),
                Method::POST | Method::PUT | Method::PATCH | Method::DELETE
            );
            let headers = request.headers_mut();
            if !headers.contains_key(header::HOST) {
                headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:7737"));
            }
            if state_changing
                && !headers.contains_key(header::ORIGIN)
                && !headers.contains_key("sec-fetch-site")
            {
                headers.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
            }
            next.run(request).await
        },
    ))
}

//! The router: every path registration, its layers and the fallback.
//!
//! Split from `http.rs` as the one `Console::router` method: the control routes, the mounted page
//! role and the `entry` install. The handlers live in their own modules; this file owns only the
//! table that wires them.

use super::*;

impl Console {
    /// Build the router. It carries no socket and no runtime: the caller decides where it listens.
    ///
    /// Two roles, one router. The control routes below hold the keys; the page role was built at
    /// load from the only three handles it may hold (the audit, the calls in flight, the clock) and
    /// is mounted from [`summrise_console_page::router`]. Its one gated route, `/events`, is wrapped
    /// here by [`page_host::operator_gate`]: only the control role can tell an operator from a
    /// stranger.
    pub fn router(&self) -> Router {
        // The table is the contract: every entry stays inside the namespace and is registered
        // below. A new `/ops/*` route must be added to both or this assertion catches the drift.
        debug_assert!(ops::OPS_ROUTES
            .iter()
            .all(|route| ops::is_ops_path(route.path)));
        let page = self.inner.page.clone();
        let mut control: Router<AppState> = Router::new()
            .route("/health", get(health))
            .route("/auth", post(authenticate))
            // The one `/next` route that survives: `--login-link` prints a URL whose `code`
            // query the React page does not redeem, and `GET /` still sends that query here.
            // It redeems the code and lands the operator on the React page; there is no page of
            // its own left. Every other `/next` route is gone with the maud surface.
            .route("/next", get(login_link))
            .route("/session", get(session_probe))
            .route("/logout", post(logout))
            .route("/enroll", post(enroll))
            .route("/enroll/status", get(enroll_status))
            // Two namespaces, because two audiences with different gates. `/devices…` is what a
            // DEVICE calls: it registers and then holds a channel, and Cloudflare Access must let it
            // through without an email login (the `console.saisi.online/devices` bypass application).
            // `/fleet…` is what the OPERATOR calls, and it must never share that prefix: a bypassed
            // request carries no `Cf-Access-Jwt-Assertion`, so an operator route under `/devices`
            // answers 401 to a page that Access just signed in — which is exactly what happened
            // (2026-10-24: the list loaded, then the page bounced to the token box).
            .route("/devices", post(register_device))
            .route("/devices/:id/channel", get(device_channel))
            .route("/mesh", get(mesh_status))
            .route("/fleet/:id/mesh", get(device_mesh_readiness))
            .route("/fleet", get(list_devices))
            .route("/fleet/:id/name", post(rename_device))
            .route(
                "/fleet/:id/connections",
                get(list_connections).post(save_connection),
            )
            .route(
                "/fleet/:id/connections/:connection",
                axum::routing::delete(remove_connection),
            )
            // The page's live catalogue: the selected device's own `tools/list`, read over the same
            // channel and operator scope `/mcp` uses. The console keeps no copy and no cache; a
            // device that cannot answer is an offline state, never a fabricated list.
            .route("/fleet/:id/tools", get(live_tool_catalogue))
            .route("/fleet/:id", axum::routing::delete(remove_device))
            // The tool catalogue the grant form reads. It is the device's own registry — the console
            // depends on `summrise-core`, so there is one list, not a copy in the page and another in
            // the device. The page still falls back to its embedded list if this route fails, but the
            // route is what makes that fallback a fallback.
            .route("/tools", get(tool_catalogue))
            .route("/grants", post(create_grant))
            // Permanent tokens an AI client can keep in a fixed configuration. The create response
            // is the only time the secret is visible; the list is metadata only.
            .route("/tokens", get(list_tokens).post(create_token))
            .route("/tokens/:id", axum::routing::delete(revoke_token))
            .route("/tokens/:id/rotate", post(rotate_token))
            // The workspace's trust profile: one read for any member, two admin-only writes. The
            // profile never widens a token's own allow-list; it narrows what a workspace member may
            // reach (see the aggregate MCP door).
            .route("/workspace", get(workspace::read_workspace))
            .route("/workspace/policy", post(workspace::set_workspace_policy))
            .route("/workspace/grants", post(workspace::grant_workspace_device))
            // The service ACL narrows the same-workspace default, and a share is the only
            // cross-workspace path: four admin writes, each one audit row.
            .route(
                "/workspace/services",
                post(workspace::grant_workspace_service),
            )
            .route(
                "/workspace/services/revoke",
                post(workspace::revoke_workspace_service),
            )
            .route(
                "/workspace/shares",
                post(workspace::share_workspace_service),
            )
            .route(
                "/workspace/shares/revoke",
                post(workspace::revoke_workspace_share),
            )
            // The peer door: one node asks to reach a service another node registered. One
            // authentication, one tenancy decision, one audit row.
            .route("/peer/resolve", post(workspace::resolve_peer))
            // T4: the one mesh broker record a workspace provisions to its devices. Any operator
            // reads it; an admin sets or clears it (the audited `workspace_policy_denied` shape).
            .route(
                "/workspace/mesh",
                get(workspace::read_workspace_mesh)
                    .post(workspace::set_workspace_mesh)
                    .delete(workspace::clear_workspace_mesh),
            )
            // P3-5 principals: one read for any member, admin-only member writes, and a join code
            // that needs no prior session. The flag off answers 404, as if none were registered.
            .route("/members", get(workspace::list_members))
            .route(
                "/members/join-codes",
                post(workspace::issue_member_join_code),
            )
            .route("/join", post(workspace::join_workspace))
            .route("/members/:id/role", post(workspace::set_member_role))
            .route("/members/:id/remove", post(workspace::remove_member))
            .route("/mcp", post(proxy_mcp))
            .route("/mcp/all", post(aggregate_mcp))
            .route("/mcp/:id", post(standard_mcp))
            // **THE TERMINAL'S OUTPUT AS ONE OPEN STREAM.** The page asked for each chunk with a
            // `terminal.read` long-poll, so every answer cost a request and the device had no reader
            // parked between them; a stream keeps the read parked and writes each answer down the
            // connection the moment it lands, which is the shape the device's own panel always had.
            .route(
                "/terminal/:device/:session/stream",
                get(terminal_stream::terminal_stream),
            )
            .route("/audit", get(audit::list_audit))
            // **THE INSTALLER THE CONSOLE WAS GIVEN.** The deployment stages
            // `SummriseSetup-<version>.exe` in `<data>/installer/`, and these two routes turn that
            // file into the Add-a-machine flow's download: the facts a person checks first, then
            // the bytes. The page is the operator's own, so the session `/audit` needs is the gate
            // here too. A console whose deployment staged nothing says so; it does not fail.
            .route("/installer", get(installer::installer_facts))
            .route("/installer/download", get(installer::installer_download))
            // **A RANGE LEAVES AS A FILE.** `/audit?from=&to=` draws a range; this answers the same
            // lines as JSON Lines, oldest first, with the filename and headers that make the file a
            // portable fact instead of a screenshot of a page. Bounded by the same scan rule as the
            // query, and a range the bound cannot prove is refused rather than silently shortened.
            .route("/audit/export", get(audit::export_audit))
            // **WHAT THE WINDOW READS.** `/audit` answers lines; this answers the file those lines
            // came from — its name, size, both ends, the one older generation, and the retention
            // rule as configured. The page states it once beside the cap sentence: that sentence
            // says what is drawn, this fact says what is read.
            .route("/audit/source", get(audit::audit_source))
            // **THE DAY, NOT THE WINDOW.** `/audit` is a bounded window; this is the local calendar
            // day, scanned backwards from the newest line to the same midnight the page's timeline
            // cuts at. The hub's day line and Activity's header read it; the window sentence keeps
            // describing the fetched window.
            .route("/audit/day", get(audit::audit_day))
            // **THE JOIN ACROSS THE TWO RECORDS.** One proxied call is a console line and a machine
            // journal pair that share `trace.call`. Only the machine can say which pairs it still
            // holds, so this route asks its own `journal.get` over the channel, once per Activity
            // window, and relays the answer. It is a read about the window, not an operator action:
            // it writes no audit line and no live event.
            .route("/audit/join", get(audit::audit_join))
            // **WHAT THE MACHINE ITSELF RECORDED.** Activity draws what the console proxied, but a
            // call that never came through here — the device's own panel, a mesh peer, a direct
            // loopback client — lives only in the machine's journal, and after a reload it exists
            // nowhere the page can reach. The machine summarises the window; this route asks for it
            // and relays the rows field by field. It is a read about the window the page draws, not
            // an operator action: it writes no audit line and no live event, and the trace it mints
            // is what keeps the machine's own `call.*` pair for the read out of Activity.
            .route("/journal/read", get(audit::journal_read))
            .route("/journal/day", get(audit::journal_day))
            // **THE FRAME ITSELF, NOT A DATA URL.** A screenshot can be megabytes; the event carries
            // a same-origin path and this route answers the bytes, behind the same operator gate the
            // page and `/audit` already use. The store is memory only, so an id that a restart or an
            // older capture forgot is a JSON 404, never a broken image.
            .route("/activity/shot/:device/:id", get(audit::activity_shot))
            // The same read as `/audit`, over the unauthenticated-refusal log. Operator-only: the
            // log holds what probing looks like, and it is surfaced read-only.
            .route("/denials", get(audit::list_denials))
            // **THE AI OPS SURFACE — REGISTERED ONCE, OWNED HERE.** The whole table is in
            // `ops::OPS_ROUTES`; M0 gave real query/events/capability/heartbeat/health handlers, and
            // the replay and indexed frame-pack doors are implemented in their own modules. The
            // capability layer below gates only `/ops/*`, so `/events` and every legacy route keep
            // their exact bytes and 1.5 s poll. Never reopen this table in a later stage: add or
            // replace the module under `ops/` instead.
            .route("/ops/query", get(ops::query::handle))
            .route("/ops/events", get(ops::events::handle))
            .route("/ops/capability", post(ops::capability::handle))
            .route("/ops/heartbeat", post(ops::heartbeat::handle))
            .route("/ops/frames", get(ops::frames::handle))
            .route("/ops/replay", get(ops::replay::handle))
            .route("/ops/frames/pack", get(ops::frames_pack::handle))
            .route("/ops/health", get(ops::health::handle))
            .route("/ops/takeover", post(ops::takeover::handle));
        // C1-2: the mint is mounted only under its flag - flag off is today's router, not a
        // registered route that answers 404. The path is the module's constant because the
        // route-document guard scans this file for literals and a gated route must not be
        // documented as an always-on row (C1-7 owns that row).
        if self.inner.c1_assertions {
            control = control.route(assertion::MINT_PATH, post(mint_assertion));
        }
        let control: Router = control.fallback(not_found).with_state(self.inner.clone());
        let router = control
            .merge(summrise_console_page::router(page))
            // The page holds no credential and cannot authenticate anyone. The operator gate belongs
            // to this role's state, and it asks only the page route that needs it.
            .layer(axum::middleware::from_fn_with_state(
                self.inner.clone(),
                page_host::operator_gate,
            ))
            .layer(axum::middleware::from_fn(no_store))
            .layer(axum::middleware::from_fn_with_state(
                self.inner.clone(),
                access_sign_in,
            ))
            // Innermost layer: a legacy path takes one `next.run` and is byte-identical; only the
            // eight registered `/ops/*` routes get a viewer and a capability decision.
            .layer(axum::middleware::from_fn_with_state(
                self.inner.clone(),
                ops_capability_gate,
            ))
            // CSRF-1 origin gate: outside `access_sign_in` (a refusal precedes any
            // session minting) and outside the ops gate (a cross-origin /ops write
            // answers csrf_origin_refused, not a capability decision). It covers the
            // merged page+control router, so a future page POST route is gated too.
            // Later-added layers run first, so this sits outside both gates above.
            .layer(axum::middleware::from_fn_with_state(
                self.inner.clone(),
                origin_gate,
            ));
        // Outermost layer: every answer, from the page's to the MCP door's, meets the client's
        // offered codings - and only a JSON one is taken up on the offer.
        let router = router.layer(CompressionLayer::new().compress_when(compressible()));
        // The one place both roles meet: the entry dispatch runs the same router through
        // `oneshot`, so an entry call meets exactly the handlers, extractors and layers a direct
        // request would - never a parallel copy of them.
        crate::entry::install(
            &self.inner.channels,
            router.clone(),
            Arc::clone(&self.inner),
            self.inner.entry_listener,
        );
        router
    }
}

//! The console's own constructors, device resolution and router: the inherent methods of
//! [`Console`](super::Console).
//!
//! Split from `http.rs` as one contiguous `impl Console` block. An inherent impl may live in any
//! module of the crate, so this is a pure move: the methods stay callable as `Console::load` and
//! `console.router()` everywhere, and the route registrations are unchanged.

use super::*;

impl Console {
    /// Load the operator secret, the grant key, the registry and the outstanding codes, using the
    /// system clock.
    pub fn load(config: &Config) -> Result<Console, StartupError> {
        Console::load_with_clock(config, system_now_ms)
    }

    /// Load with an injected clock. Tests use this to reach a session's expiry without waiting a day.
    pub fn load_with_clock<F>(config: &Config, now: F) -> Result<Console, StartupError>
    where
        F: Fn() -> u64 + Send + Sync + 'static,
    {
        Console::load_with_clock_and_timeout(config, now, Duration::from_secs(30))
    }

    /// Load with an injected clock and `/mcp` timeout.
    ///
    /// The timeout is the operator's wait for a device answer: 30 seconds in production, shorter in
    /// tests that observe the timeout rather than wait it out.
    pub fn load_with_clock_and_timeout<F>(
        config: &Config,
        now: F,
        mcp_timeout: Duration,
    ) -> Result<Console, StartupError>
    where
        F: Fn() -> u64 + Send + Sync + 'static,
    {
        Console::load_with_clock_timeout_and_audit_cap(
            config,
            now,
            mcp_timeout,
            crate::audit::AUDIT_MAX_BYTES,
        )
    }

    /// Load with every tunable injected: the clock, the `/mcp` bound, and the audit cap.
    ///
    /// The cap is a parameter for the same reason the clock is one: a rotation that takes 8 MiB to
    /// reach is a rotation no test observes, and the discipline it encodes is the device audit's.
    pub fn load_with_clock_timeout_and_audit_cap<F>(
        config: &Config,
        now: F,
        mcp_timeout: Duration,
        audit_max_bytes: u64,
    ) -> Result<Console, StartupError>
    where
        F: Fn() -> u64 + Send + Sync + 'static,
    {
        let operator_token = load_operator_token(&config.operator_token_file)?;
        let grant_key = load_grant_key(&config.grant_key_file)?;
        // One workspace id, resolved once at load from the persisted file. The registries below
        // adopt legacy rows into this same id, so every store agrees on what "owned" means.
        let workspace = Workspace::local(&config.data)?;
        // The subkey chain is verified once, against this workspace's epoch: a certificate that
        // cannot sign this workspace's assertions refuses startup, never falls back to the root.
        let subkey = load_subkey(
            config.subkey.as_ref(),
            &grant_key.verifying_key(),
            workspace.grant_epoch,
            (now)(),
        )?;
        let revocations = crate::revocations::Revocations::load(
            &config.data,
            &grant_key,
            &workspace.id.to_string(),
            subkey.as_ref(),
            (now)(),
        );
        let devices = DeviceRegistry::load(&config.data)?;
        let tokens = Tokens::load(&config.data)?;
        let connections = connections::Connections::load(&config.data)?;
        let codes = EnrollmentCodes::load(&config.data)?;
        let joins = JoinCodes::load(&config.data)?;
        let p3_principals =
            std::env::var_os("SUMMRISE_P3_PRINCIPALS").is_some_and(|value| value == "1");
        let c1_assertions =
            std::env::var_os("SUMMRISE_C1_ASSERTIONS").is_some_and(|value| value == "1");
        let allowed_origins = parse_allowed_origins(
            std::env::var_os(ALLOWED_ORIGINS_ENV).map(|value| value.to_string_lossy().into_owned()),
        )?;
        let secure_cookie = parse_secure_cookie(
            std::env::var_os(SECURE_COOKIE_ENV).map(|value| value.to_string_lossy().into_owned()),
        )?;
        if secure_cookie == SecureCookieMode::Never {
            eprintln!(
                "summrise-console: {SECURE_COOKIE_ENV}=0: session cookies will not carry Secure; \
                 use this only on a plaintext deployment"
            );
        }
        // One clock for the console and the channel registry: the audit's lines, timestamped here,
        // are what the fleet subtracts, so the registry must not read the wall clock itself.
        let now: Now = Arc::new(now);
        let audit = Audit::new(&config.data, audit_max_bytes);
        let running = Arc::new(crate::running::Running::new(RUNS_MAX_PROXY_WAIT));

        let ops_mode = ops::OpsMode::from_env();
        let page = page_host::build_page(
            &config.version,
            ops_mode.as_str(),
            audit.clone(),
            running.clone(),
            now.clone(),
            workspace.id,
            // The manifest pin is the grant key's public half — the same key
            // every device pins (control_plane.rs). Same caliber as the
            // device entry door (task-55).
            Some(grant_key.verifying_key().to_bytes()),
        )?;
        Ok(Console {
            inner: Arc::new(Inner {
                operator_token,
                grant_key,
                subkey,
                workspace: Mutex::new(workspace),
                workspace_write: tokio::sync::Mutex::new(()),
                sessions: Mutex::new(crate::auth::load_sessions(&config.data, (now)())),
                devices: Mutex::new(devices),
                tokens: Mutex::new(tokens),
                connections: Mutex::new(connections),
                captures: crate::captures::Captures::new(),
                codes: Mutex::new(codes),
                joins: Mutex::new(joins),
                p3_principals,
                c1_assertions,
                allowed_origins,
                secure_cookie,
                channels: ChannelRegistry::recording(audit.clone(), now.clone()),
                audit,
                denials: Denials::new(&config.data),
                running,
                page,
                mcp_timeout,
                now,
                started: Instant::now(),
                version: config.version.clone(),
                data: config.data.clone(),
                revocations,
                trusted_proxy: config.trusted_proxy,
                ops_policy: config.ops_policy.clone(),
                mesh_broker: config.mesh_broker.clone(),
                mesh_broker_trust: config.mesh_broker_trust.clone(),
                txns: TxnBook::default(),
                ops: ops::OpsHub::new(ops_mode),
                ops_frames: ops::frames::FeedRegistry::new(ops::frames::FrameFeedSettings::new(
                    config.ops_frame_upstream.clone(),
                    match &config.ops_device_token_file {
                        Some(path) => Some(load_ops_device_token(path)?),
                        None => None,
                    },
                    config.ops_frame_device.clone(),
                )),
                entry_listener: config.entry_listener,
                access: match &config.access {
                    Some(access) => Some(
                        crate::access::Access::from_jwks_file(
                            &access.jwks,
                            &access.audience,
                            &access.issuer,
                        )
                        .map_err(|error| StartupError::Access(error.to_string()))?,
                    ),
                    None => None,
                },
            }),
        })
    }

    /// Resolve one service question in this console's own workspace, for a verified allow-list.
    ///
    /// A library seam for the P4 router role: no route is mounted and no `/mcp/all` answer changes.
    /// The workspace, its epoch and the caller's epoch come from verified console state, never from
    /// the request, so a caller cannot name another workspace or replay a revoked credential.
    pub fn resolve_service(
        &self,
        request: &summrise_protocol::ResolveRequest,
        allowed: &[String],
        credential_epoch: u64,
    ) -> Result<summrise_protocol::ResolveReply, crate::router::ResolveRefusal> {
        if request.wrong_door() {
            return Err(crate::router::ResolveRefusal::WrongDoor);
        }
        let (workspace, workspace_epoch) = {
            let workspace = lock(&self.inner.workspace);
            (workspace.id, workspace.grant_epoch)
        };
        let devices: Vec<crate::router::ResolveDevice> = lock(&self.inner.devices)
            .list_for(&workspace)
            .into_iter()
            .map(|device| crate::router::ResolveDevice {
                id: device.id,
                name: device.name,
            })
            .collect();
        // A token may only reach machines that are both in this workspace and on its allow-list.
        let allowed: Vec<String> = allowed
            .iter()
            .filter(|id| devices.iter().any(|device| &device.id == *id))
            .cloned()
            .collect();
        let name = match request {
            summrise_protocol::ResolveRequest::V1(request) => request.service.name.as_str(),
            summrise_protocol::ResolveRequest::Legacy(Value::String(value)) => value.as_str(),
            summrise_protocol::ResolveRequest::Legacy(_) => "",
        };
        // A legacy bare value may be an arbitrary device label, not a ServiceName (ADR §1).
        // Only a valid service spelling consults the directory; the id/name paths stay verbatim.
        let holders = summrise_protocol::ServiceName::parse(name)
            .map(|name| self.inner.channels.route_service(&workspace, &name))
            .unwrap_or_default();
        crate::router::resolve(
            request,
            &crate::router::ResolveScope {
                workspace_epoch,
                credential_epoch,
                allowed: &allowed,
                devices: &devices,
            },
            &holders,
        )
    }

    /// The control router's route table, in registration order: the one place the paths and
    /// their method routers are named together. [`Console::router`] builds the served router
    /// by folding this table, and [`Console::registered_route_paths`] reads the same table, so
    /// the registered-paths list a contract compares against the route document is the list
    /// that was actually mounted — there is no second copy to drift.
    ///
    /// `include_mint` mounts the C1 mint entry: `router()` passes the live flag, the registry
    /// passes `true` (the mint is a real registered route whenever its flag is on, and the
    /// document's row plus the runtime probes cover both flag states).
    fn control_route_table(
        include_mint: bool,
    ) -> Vec<(&'static str, axum::routing::MethodRouter<AppState>)> {
        let mut table: Vec<(&'static str, axum::routing::MethodRouter<AppState>)> = vec![
            ("/health", get(health)),
            ("/auth", post(authenticate)),
            // The one `/next` route that survives: `--login-link` prints a URL whose `code`
            // query the React page does not redeem, and `GET /` still sends that query here.
            // It redeems the code and lands the operator on the React page; there is no page of
            // its own left. Every other `/next` route is gone with the maud surface.
            ("/next", get(login_link)),
            ("/session", get(session_probe)),
            ("/logout", post(logout)),
            ("/enroll", post(enroll)),
            ("/enroll/status", get(enroll_status)),
            // Two namespaces, because two audiences with different gates. `/devices…` is what a
            // DEVICE calls: it registers and then holds a channel, and Cloudflare Access must let it
            // through without an email login (the `console.saisi.online/devices` bypass application).
            // `/fleet…` is what the OPERATOR calls, and it must never share that prefix: a bypassed
            // request carries no `Cf-Access-Jwt-Assertion`, so an operator route under `/devices`
            // answers 401 to a page that Access just signed in — which is exactly what happened
            // (2026-10-24: the list loaded, then the page bounced to the token box).
            ("/devices", post(register_device)),
            ("/devices/:id/channel", get(device_channel)),
            ("/mesh", get(mesh_status)),
            ("/fleet/:id/mesh", get(device_mesh_readiness)),
            ("/fleet", get(list_devices)),
            ("/fleet/:id/name", post(rename_device)),
            (
                "/fleet/:id/connections",
                get(list_connections).post(save_connection),
            ),
            (
                "/fleet/:id/connections/:connection",
                axum::routing::delete(remove_connection),
            ),
            // The page's live catalogue: the selected device's own `tools/list`, read over the same
            // channel and operator scope `/mcp` uses. The console keeps no copy and no cache; a
            // device that cannot answer is an offline state, never a fabricated list.
            ("/fleet/:id/tools", get(live_tool_catalogue)),
            ("/fleet/:id", axum::routing::delete(remove_device)),
            // The tool catalogue the grant form reads. It is the device's own registry — the console
            // depends on `summrise-core`, so there is one list, not a copy in the page and another in
            // the device. The page still falls back to its embedded list if this route fails, but the
            // route is what makes that fallback a fallback.
            ("/tools", get(tool_catalogue)),
            ("/grants", post(create_grant)),
            // Permanent tokens an AI client can keep in a fixed configuration. The create response
            // is the only time the secret is visible; the list is metadata only.
            ("/tokens", get(list_tokens).post(create_token)),
            ("/tokens/:id", axum::routing::delete(revoke_token)),
            ("/tokens/:id/rotate", post(rotate_token)),
            // The workspace's trust profile: one read for any member, two admin-only writes. The
            // profile never widens a token's own allow-list; it narrows what a workspace member may
            // reach (see the aggregate MCP door).
            ("/workspace", get(workspace::read_workspace)),
            ("/workspace/policy", post(workspace::set_workspace_policy)),
            ("/workspace/grants", post(workspace::grant_workspace_device)),
            (
                "/workspace/grants/revoke",
                post(workspace::revoke_workspace_device),
            ),
            // The service ACL narrows the same-workspace default, and a share is the only
            // cross-workspace path: four admin writes, each one audit row.
            (
                "/workspace/services",
                post(workspace::grant_workspace_service),
            ),
            (
                "/workspace/services/revoke",
                post(workspace::revoke_workspace_service),
            ),
            (
                "/workspace/shares",
                post(workspace::share_workspace_service),
            ),
            (
                "/workspace/shares/revoke",
                post(workspace::revoke_workspace_share),
            ),
            // The peer door: one node asks to reach a service another node registered. One
            // authentication, one tenancy decision, one audit row.
            ("/peer/resolve", post(workspace::resolve_peer)),
            // T4: the one mesh broker record a workspace provisions to its devices. Any operator
            // reads it; an admin sets or clears it (the audited `workspace_policy_denied` shape).
            (
                "/workspace/mesh",
                get(workspace::read_workspace_mesh)
                    .post(workspace::set_workspace_mesh)
                    .delete(workspace::clear_workspace_mesh),
            ),
            // P3-5 principals: one read for any member, admin-only member writes, and a join code
            // that needs no prior session. The flag off answers 404, as if none were registered.
            ("/members", get(workspace::list_members)),
            (
                "/members/join-codes",
                post(workspace::issue_member_join_code),
            ),
            ("/join", post(workspace::join_workspace)),
            ("/members/:id/role", post(workspace::set_member_role)),
            ("/members/:id/remove", post(workspace::remove_member)),
            ("/mcp", post(proxy_mcp)),
            ("/mcp/all", post(aggregate_mcp)),
            ("/mcp/:id", post(standard_mcp)),
            // **THE TERMINAL'S OUTPUT AS ONE OPEN STREAM.** The page asked for each chunk with a
            // `terminal.read` long-poll, so every answer cost a request and the device had no reader
            // parked between them; a stream keeps the read parked and writes each answer down the
            // connection the moment it lands, which is the shape the device's own panel always had.
            (
                "/terminal/:device/:session/stream",
                get(terminal_stream::terminal_stream),
            ),
            ("/audit", get(audit::list_audit)),
            // **THE INSTALLER THE CONSOLE WAS GIVEN.** The deployment stages
            // `SummriseSetup-<version>.exe` in `<data>/installer/`, and these two routes turn that
            // file into the Add-a-machine flow's download: the facts a person checks first, then
            // the bytes. The page is the operator's own, so the session `/audit` needs is the gate
            // here too. A console whose deployment staged nothing says so; it does not fail.
            ("/installer", get(installer::installer_facts)),
            ("/installer/download", get(installer::installer_download)),
            // **A RANGE LEAVES AS A FILE.** `/audit?from=&to=` draws a range; this answers the same
            // lines as JSON Lines, oldest first, with the filename and headers that make the file a
            // portable fact instead of a screenshot of a page. Bounded by the same scan rule as the
            // query, and a range the bound cannot prove is refused rather than silently shortened.
            ("/audit/export", get(audit::export_audit)),
            // **WHAT THE WINDOW READS.** `/audit` answers lines; this answers the file those lines
            // came from — its name, size, both ends, the one older generation, and the retention
            // rule as configured. The page states it once beside the cap sentence: that sentence
            // says what is drawn, this fact says what is read.
            ("/audit/source", get(audit::audit_source)),
            // **THE DAY, NOT THE WINDOW.** `/audit` is a bounded window; this is the local calendar
            // day, scanned backwards from the newest line to the same midnight the page's timeline
            // cuts at. The hub's day line and Activity's header read it; the window sentence keeps
            // describing the fetched window.
            ("/audit/day", get(audit::audit_day)),
            // **THE JOIN ACROSS THE TWO RECORDS.** One proxied call is a console line and a machine
            // journal pair that share `trace.call`. Only the machine can say which pairs it still
            // holds, so this route asks its own `journal.get` over the channel, once per Activity
            // window, and relays the answer. It is a read about the window, not an operator action:
            // it writes no audit line and no live event.
            ("/audit/join", get(audit::audit_join)),
            // **WHAT THE MACHINE ITSELF RECORDED.** Activity draws what the console proxied, but a
            // call that never came through here — the device's own panel, a mesh peer, a direct
            // loopback client — lives only in the machine's journal, and after a reload it exists
            // nowhere the page can reach. The machine summarises the window; this route asks for it
            // and relays the rows field by field. It is a read about the window the page draws, not
            // an operator action: it writes no audit line and no live event, and the trace it mints
            // is what keeps the machine's own `call.*` pair for the read out of Activity.
            ("/journal/read", get(audit::journal_read)),
            ("/journal/day", get(audit::journal_day)),
            // **THE FRAME ITSELF, NOT A DATA URL.** A screenshot can be megabytes; the event carries
            // a same-origin path and this route answers the bytes, behind the same operator gate the
            // page and `/audit` already use. The store is memory only, so an id that a restart or an
            // older capture forgot is a JSON 404, never a broken image.
            ("/activity/shot/:device/:id", get(audit::activity_shot)),
            // The same read as `/audit`, over the unauthenticated-refusal log. Operator-only: the
            // log holds what probing looks like, and it is surfaced read-only.
            ("/denials", get(audit::list_denials)),
            // **THE AI OPS SURFACE — REGISTERED ONCE, OWNED HERE.** The whole table is in
            // `ops::OPS_ROUTES`; M0 gave real query/events/capability/heartbeat/health handlers, and
            // the replay and indexed frame-pack doors are implemented in their own modules. The
            // capability layer below gates only `/ops/*`, so `/events` and every legacy route keep
            // their exact bytes and 1.5 s poll. Never reopen this table in a later stage: add or
            // replace the module under `ops/` instead.
            ("/ops/query", get(ops::query::handle)),
            ("/ops/events", get(ops::events::handle)),
            ("/ops/capability", post(ops::capability::handle)),
            ("/ops/heartbeat", post(ops::heartbeat::handle)),
            ("/ops/frames", get(ops::frames::handle)),
            ("/ops/replay", get(ops::replay::handle)),
            ("/ops/frames/pack", get(ops::frames_pack::handle)),
            ("/ops/health", get(ops::health::handle)),
            ("/ops/takeover", post(ops::takeover::handle)),
        ];
        // C1-2: the mint is mounted only under its flag — flag off is today's router, not a
        // registered route that answers 404. The path is the module's constant, so this table,
        // the served router and the registry all spell it from the one definition.
        if include_mint {
            table.push((assertion::MINT_PATH, post(mint_assertion)));
        }
        table
    }

    /// Every path the assembled router registers, in registration order: the control table
    /// above (with the flag-gated mint included, see [`Console::control_route_table`]) plus
    /// the page role's paths from `summrise_console_page::route_paths`, which reads the same
    /// tables its routers are built from. This is the list the routes-document contract
    /// compares against `docs/CONSOLE-ROUTES.md`.
    pub fn registered_route_paths() -> Vec<&'static str> {
        let mut paths: Vec<&'static str> = Self::control_route_table(true)
            .into_iter()
            .map(|(path, _route)| path)
            .collect();
        paths.extend(summrise_console_page::route_paths());
        paths
    }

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
        let mut control: Router<AppState> = Router::new();
        for (path, route) in Self::control_route_table(self.inner.c1_assertions) {
            control = control.route(path, route);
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

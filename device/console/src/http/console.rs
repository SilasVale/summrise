//! The console's own constructors and router: the inherent methods of [`Console`](super::Console).
//!
//! Split from `http.rs` as one contiguous `impl Console` block. An inherent impl may live in any
//! module of the crate, so this is a pure move: the methods stay callable as `Console::load` and
//! `console.router()` everywhere, and the route registrations are unchanged.

use super::*;

impl Console {
    /// Load the grant key, the registry and the outstanding codes, using the system clock.
    pub fn load(config: &Config) -> Result<Console, StartupError> {
        Console::load_with_clock(config, system_now_ms)
    }

    /// Load with an injected clock. Tests use this to reach a session's expiry without waiting a day.
    pub fn load_with_clock<F>(config: &Config, now: F) -> Result<Console, StartupError>
    where
        F: Fn() -> u64 + Send + Sync + 'static,
    {
        Console::load_with_clock_and_audit_cap(config, now, crate::audit::AUDIT_MAX_BYTES)
    }

    /// Load with the clock and the audit cap injected.
    ///
    /// The cap is a parameter for the same reason the clock is one: a rotation that takes 8 MiB to
    /// reach is a rotation no test observes, and the discipline it encodes is the device audit's.
    pub fn load_with_clock_and_audit_cap<F>(
        config: &Config,
        now: F,
        audit_max_bytes: u64,
    ) -> Result<Console, StartupError>
    where
        F: Fn() -> u64 + Send + Sync + 'static,
    {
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
        let c1_assertions =
            std::env::var_os("SUMMRISE_C1_ASSERTIONS").is_some_and(|value| value == "1");
        // One clock for the console and the channel registry: the audit's lines, timestamped here,
        // are what the fleet subtracts, so the registry must not read the wall clock itself.
        let now: Now = Arc::new(now);
        let audit = Audit::new(&config.data, audit_max_bytes);

        Ok(Console {
            inner: Arc::new(Inner {
                grant_key,
                subkey,
                workspace: Mutex::new(workspace),
                devices: Mutex::new(devices),
                tokens: Mutex::new(tokens),
                c1_assertions,
                channels: ChannelRegistry::recording(audit.clone(), now.clone()),
                audit,
                denials: Denials::new(&config.data),
                now,
                started: Instant::now(),
                version: config.version.clone(),
                data: config.data.clone(),
                revocations,
                entry_listener: config.entry_listener,
            }),
        })
    }

    /// Resolve one service question in this console's own workspace, for a verified allow-list.
    ///
    /// A library seam for the P4 router role: no route is mounted (the console's `/mcp*` doors
    /// retired in S5 P3). The workspace, its epoch and the caller's epoch come from verified
    /// console state, never from the request, so a caller cannot name another workspace or replay a
    /// revoked credential.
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

    /// The console's remaining route table, in registration order: the one place the paths and
    /// their method routers are named together. [`Console::router`] builds the served router
    /// by folding this table, and [`Console::registered_route_paths`] reads the same table, so
    /// the registered-paths list a contract compares against the route document is the list
    /// that was actually mounted — there is no second copy to drift.
    ///
    /// C3b of C5b M3b removed the 34 control pairs (30 paths) this table used to carry: enrollment,
    /// registration, grants, tokens, fleet, tools, workspace, members, peer resolution, mesh and
    /// the principal-assertion mint moved to `summrise-control` (or were retired/replaced there).
    /// C5c-3 moved the page origin to the device entry: the seven page-role routes (`/`, `/app`,
    /// `/favicon.ico`, `/assets/icon*`, `/events`) and the console `/next` row are no longer
    /// mounted here. S5 P2/P3 retired the nine `/ops/*` rows, the three `/mcp*` doors, the terminal
    /// stream, `/activity/shot` and `/fleet/:id/tools`, leaving 16 pairs. T4b then retired the
    /// eight console J rows (`/audit*`, `/journal*`, `/denials`): the hub entry serves the seven J
    /// routes (`device/device/src/entry/reads/`) and `/denials` is retired, so every one of those
    /// paths is now a closed 404 here (`http/middleware.rs::not_found`). C5c-5 retired the
    /// console's own browser session: `/auth`, `/session`, `/logout` and `/join` are closed 404s
    /// too (a browser signs in at the hub entry; member redemption through `/join` is retired),
    /// and no cookie, CSRF origin gate or operator token is read here. What remains is the four
    /// console rows still owned by later slices: `/health`, the device channel (C5d) and the
    /// installer rows (C5e).
    fn control_route_table() -> Vec<(&'static str, axum::routing::MethodRouter<AppState>)> {
        vec![
            ("/health", get(health)),
            // The device channel is what a registered machine holds. Registration itself
            // (`POST /devices`) moved to the control role's pre-auth router; this row stays with
            // the channel until S5 deletes it.
            ("/devices/:id/channel", get(device_channel)),
            // **THE INSTALLER THE CONSOLE WAS GIVEN.** The deployment stages
            // `SummriseSetup-<version>.exe` in `<data>/installer/`, and these two routes turn that
            // file into the Add-a-machine flow's download: the facts a person checks first, then
            // the bytes. The page is the operator's own, so the same entry-principal gate guards
            // them: no browser session, no cookie. A console whose deployment staged nothing says
            // so; it does not fail.
            ("/installer", get(installer::installer_facts)),
            ("/installer/download", get(installer::installer_download)),
        ]
    }

    /// Every path the assembled router registers, in registration order: the remaining control
    /// table above. The page role's paths are not appended any more (C5c-3): the console serves no
    /// page or brand asset, so the router mounts only this table. This is the list the
    /// routes-document contract compares against `docs/CONSOLE-ROUTES.md`.
    pub fn registered_route_paths() -> Vec<&'static str> {
        Self::control_route_table()
            .into_iter()
            .map(|(path, _route)| path)
            .collect()
    }

    /// Build the router. It carries no socket and no runtime: the caller decides where it listens.
    ///
    /// One role, one router. The console serves its own rows only: the page, its brand assets and
    /// the `/events` stream are the device entry's since C5c-3, so there is no page router to merge
    /// and no page gate to install.
    pub fn router(&self) -> Router {
        let mut control: Router<AppState> = Router::new();
        for (path, route) in Self::control_route_table() {
            control = control.route(path, route);
        }
        let control: Router = control.fallback(not_found).with_state(self.inner.clone());
        let router = control.layer(axum::middleware::from_fn(no_store));
        // Outermost layer: every answer, from the installer's to the MCP door's, meets the client's
        // offered codings - and only a JSON one is taken up on the offer.
        let router = router.layer(CompressionLayer::new().compress_when(compressible()));
        // The entry dispatch runs the same router through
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

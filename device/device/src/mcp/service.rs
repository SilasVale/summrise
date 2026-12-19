//! The MCP service wiring: the streamable-HTTP service and the registries behind it.

use super::*;

/// The MCP service the HTTP router mounts at `/mcp`.
///
/// Stateful sessions and SSE responses: the standard streamable-HTTP shape, which an rmcp client
/// speaks without configuration. The allowed hosts are rmcp's loopback default, matching the only
/// address this device listens on. `limits` is the terminal capability's; production passes
/// [`terminal::Limits::default`], and an in-process test shortens the write bound. `restart` is the
/// router's one hook: the same closure the panel's enrollment asks, so both supervised paths exit by
/// the same code.
/// The service and the registries the device owns behind it. Named so the run loop can take the
/// runs handle without another long tuple in every caller's signature.
pub(crate) type ServiceWithRegistries = (
    StreamableHttpService<DeviceServer, super::session_watch::ObservedSessionManager>,
    Arc<terminal::PtyRegistry>,
    Arc<browser::BrowserRegistry>,
    Arc<TxnRegistry>,
    Arc<runs::Runs>,
    Arc<DeviceServer>,
);

/// The MCP service plus the terminal, browser, transaction and run registries behind it, so the
/// device's own panel can list the live sessions without a second registry, and the run loop can
/// shut the browser down and drain accepted workers before the process ends: one machine, one set
/// of terminals, one browser.
#[cfg(test)] // only the terminal wiring test calls the 10-argument form; the router shares a store
#[allow(clippy::too_many_arguments)] // one argument per capability the process owns, like `router_with`
pub(crate) fn service_with_terminal(
    config: &Config,
    limits: terminal::Limits,
    audit: Arc<Audit>,
    mesh: Option<crate::mesh::MeshLink>,
    restart: restart::Hook,
    plugins: Arc<PluginHost>,
    bus: Option<Arc<summrise_bus::Bus>>,
    boot: &str,
) -> ServiceWithRegistries {
    // A caller with no panel (an in-process test) gets its own fresh store; it never has to share
    // captures with anything. The router uses the `_and_baselines` form below so one store is shared
    // by the MCP capture seam and the panel's read side.
    service_with_terminal_and_baselines(
        config,
        limits,
        audit,
        mesh,
        restart,
        plugins,
        bus,
        boot,
        Arc::new(Baselines::new()),
        crate::remote::NonceLog::new(),
        crate::principal::ReplayLog::new(),
        crate::mesh::DialSlot::new(),
    )
}

/// Arm the shared revocation pin from disk, unconditionally, before any spawn.
///
/// A pin file this boot cannot verify (no pinned key or no workspace pin) must fail closed from
/// the first admission. S5 P4 retired the console channel whose attach path used to run the
/// verified load; that load now happens here, right after the mark, with the build root pin and
/// the boot pin the startup installed. A verified snapshot installs and clears the mark; with no
/// file on disk the mark is a no-op and a never-pinned device is unchanged. The mark is armed
/// before the mesh link spawns below, so a device that cannot verify its stored snapshot refuses
/// every peer from the first admission rather than reading it as an empty set.
pub(super) fn arm_revocation_pin_from_disk(server: &DeviceServer) {
    let pin = server.revocations();
    pin.mark_unreadable_if_file_present();
    let (Ok(key), Some(workspace)) = (
        crate::build_pin::pinned_console_key(),
        crate::node::current_pin(),
    ) else {
        return;
    };
    match pin.load(&key, workspace.workspace()) {
        Ok(Some(epoch)) => {
            eprintln!("summrise-device: the peer revocation snapshot at epoch {epoch} is loaded")
        }
        Ok(None) => {}
        Err(error) => {
            eprintln!("summrise-device: the peer revocation snapshot was not loaded: {error}")
        }
    }
}

/// The same service, with the caller's one boot-scoped baseline store shared into it.
#[allow(clippy::too_many_arguments)] // one argument per capability the process owns, like `router_with`
pub(crate) fn service_with_terminal_and_baselines(
    config: &Config,
    limits: terminal::Limits,
    audit: Arc<Audit>,
    mesh: Option<crate::mesh::MeshLink>,
    restart: restart::Hook,
    plugins: Arc<PluginHost>,
    bus: Option<Arc<summrise_bus::Bus>>,
    boot: &str,
    baselines: Arc<Baselines>,
    nonces: crate::remote::NonceLog,
    principal_replay: crate::principal::ReplayLog,
    mesh_dial: crate::mesh::DialSlot,
) -> ServiceWithRegistries {
    // The device wire id's first 16 hex characters prefix every task id this boot mints. A
    // device that has not minted an identity yet (or whose identity file is unreadable) folds
    // the empty value into a stable prefix; the unreadable case is logged, never silently
    // treated as a real identity. Task ids stay opaque parseable ids either way.
    let device_wire = match crate::identity::peer_id(&config.data) {
        Ok(id) => id.unwrap_or_default(),
        Err(error) => {
            eprintln!(
                "summrise-device: device identity is unreadable ({error}); task ids use the \
                 boot-stable fallback prefix"
            );
            String::new()
        }
    };
    let server = Arc::new(
        DeviceServer::new_with_plugins(config, limits, plugins)
            .with_txn_boot(boot, &device_wire)
            .with_restart(restart)
            .with_audit(audit)
            .with_bus(bus.clone())
            .with_baselines(baselines)
            .with_nonces(nonces)
            .with_principal_replay(principal_replay),
    );
    // The revocation pin is armed before the spawn below: a mesh link is optional, and hanging
    // this on its verified-load path would leave the mesh doors open whenever no link is armed.
    arm_revocation_pin_from_disk(&server);
    let terminal = Arc::clone(&server.terminal);
    let browser = Arc::clone(&server.browser);
    let txns = Arc::clone(&server.txns);
    // The run loop owns the last act too: the same registry the MCP service serves is the one
    // whose still-live workers must be bounded at shutdown.
    let runs = Arc::clone(&server.runs);
    terminal.attach_txn_cleanup(Arc::clone(&txns), Arc::clone(&server.audit));
    terminal.attach_browser_cleanup(Arc::clone(&browser));
    spawn_txn_reaper(
        Arc::clone(&txns),
        Arc::clone(&server.audit),
        Arc::clone(&browser),
        bus.clone(),
    );
    if let Some(bus) = &bus {
        terminal.attach_bus(Arc::clone(bus));
        server.plugins.attach_bus(Arc::clone(bus));
    }
    // A rule created in an earlier boot must be LISTENING before any client asks about it, so the
    // executors start with the device rather than with the first `forward.list`.
    server.forwards.start();
    // The sweeper is the device's, not a client's: it holds a weak reference, so the children are
    // closed when the service (and its registry) is dropped.
    server.terminal.spawn_sweeper();
    // The monitors' probe loops belong to the registry, not to an MCP session; a loaded watch
    // starts probing at startup, before any client asks for its status.
    server.monitor.spawn();
    // A mesh peer reaches the same handler the loopback surface does, over the device's own
    // identity: a call and its audit line are the same code whichever transport delivered it. The
    // link is armed only when the operator configured one (S5 P4 retired the console channel).
    if let Some(link) = mesh {
        // The slot the serving session publishes its `DialHandle` into, by join
        // generation; entry target forwarding (C3-5 S3) and the hub's control broadcast (M5
        // P7) read the same slot, so no second session is joined under the device identity.
        crate::mesh::spawn(link, (*server).clone(), mesh_dial);
    }
    // D10: the session manager wraps rmcp's local manager to observe stateful disconnects (a
    // closed session / abandoned request stream cancels in-flight calls and marks the task
    // `ai_detached`), while keeping rmcp's session semantics for resumable GET streams.
    let service = StreamableHttpService::new(
        {
            let server = Arc::clone(&server);
            move || Ok((*server).clone())
        },
        Arc::new(super::session_watch::ObservedSessionManager::new(
            Arc::downgrade(&server),
        )),
        StreamableHttpServerConfig::default(),
    );
    (service, terminal, browser, txns, runs, server)
}

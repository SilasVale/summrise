//! The HTTP server's lifecycle: binding loopback, serving the router, and the bounded stop.
//!
//! [`serve`] is the production entry (the launcher's run loop calls it); the shutdown signal and
//! the final worker drain are its two halves of an orderly stop. The router itself and the
//! routes are [`crate::http::router`]'s.

use super::*;

/// The upper bound on the shutdown drain of accepted `wait: false` workers.
const DRAIN_DEADLINE_MS: u64 = 2_000;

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
    mesh: Option<crate::mesh::MeshLink>,
    hub: Option<crate::hub::HubRuntime>,
    helper: Option<Arc<helper::Helper>>,
    plugins: Arc<PluginHost>,
    bus: Option<Arc<summrise_bus::Bus>>,
    txn_boot: String,
) -> io::Result<()> {
    // A supervised app restarts through the launcher after the answer reaches the page or the MCP
    // client; a standalone process has no supervisor to bring it back, so its handlers never call
    // this hook. One closure serves both the enrollment and `host.restart`.
    //
    let restart = restart::exit_soon();
    // The hub entry dials the mesh with the same link the loopback router's mesh service joins.
    let mesh_for_entry = mesh.clone();
    // M5 P7: the hub's control broadcast reads the serving session's `DialHandle` from this
    // one slot (`mesh::spawn` publishes it and follows re-joins), so no second session is
    // joined under the hub identity.
    let mesh_dial = crate::mesh::DialSlot::new();
    let mesh_for_hostless = mesh.clone();
    let broadcast_over_mesh = hub.is_some() && mesh.is_some();
    let (app, browser, _txns, runs, server) = router::router_with_browser(
        &config,
        store,
        terminal::Limits::default(),
        mesh,
        helper,
        restart,
        plugins,
        bus.clone(),
        txn_boot.as_str(),
        None,
        None,
        Some(mesh_dial.clone()),
    );
    // Slice 2 (hostless membership): open this device's hostless node from
    // `<data>/group-hostless/v1/` beside the slice-1 ledger, with the cached/seeded mesh transport
    // (bounded broker lookup, direct candidates first) and install it before slice 3's direct-MCP
    // hooks. A corrupt store is logged and installs nothing; page handlers see hostless state on
    // disk without a node and answer a closed `storage_error` instead of falling back to host mode.
    // A device with no hostless state and a legacy host config keeps the legacy handlers.
    {
        match crate::identity::load_or_mint(&config.data) {
            Ok(identity) => {
                let key = ed25519_dalek::SigningKey::from_bytes(&identity.private_bytes());
                let transport: std::sync::Arc<dyn crate::group::hostless::Transport> =
                    match &mesh_for_hostless {
                        Some(link) => std::sync::Arc::new(
                            crate::group::hostless::MeshTransport::from_link(
                                link.clone(),
                                mesh_dial.clone(),
                            ),
                        ),
                        None => std::sync::Arc::new(crate::group::hostless::MeshTransport::new(
                            mesh_dial.clone(),
                        )),
                    };
                match crate::group::hostless::HostlessNode::new(
                    &config.data,
                    key,
                    transport,
                    config.port,
                ) {
                    Ok(node) => {
                        let node = std::sync::Arc::new(node);
                        crate::group::hostless::install(std::sync::Arc::clone(&node));
                        node.spawn_background();
                    }
                    Err(error) => eprintln!(
                        "summrise-device: hostless group store could not be opened: {error}"
                    ),
                }
            }
            Err(error) => eprintln!(
                "summrise-device: hostless group service unavailable: device identity could not be loaded ({error})"
            ),
        }
    }
    // Slice 3 (direct one-hop MCP/audit): when this process runs a hostless group node, install
    // the target hooks (`mcp.call`/`audit.read`), the caller-side backend and the group audit
    // store. A no-op without a hostless node, so legacy host mode is untouched. The hostless node
    // itself must be installed before this line (slice 2 boot wiring).
    crate::group::direct_mcp::wire::install_target(
        std::sync::Arc::clone(&server),
        config.data.clone(),
    );
    // The router armed the mesh link; a hub with a mesh link now attaches the control-fact
    // broadcaster, which flushes the boot fact the role published into the pending sink and
    // follows every later bump/removal fact. Attached before the entry binds.
    let _control_broadcast = match (&hub, broadcast_over_mesh) {
        (Some(hub), true) => Some(crate::control_broadcast::attach(
            std::sync::Arc::clone(&hub.control),
            &hub.fact_sink,
            mesh_dial,
        )),
        _ => None,
    };
    // The group host: only the hub role serves group RPC. Its store migrates/opens from the
    // control role's current devices (`<control>/group.json`) and the host is installed into the
    // mesh hook before the hub entry binds, so the first group frame a member sends finds it.
    // A store that cannot open is a startup refusal, never a silent downgrade to a device that
    // ignores group frames; a non-hub device installs nothing and answers `group_disabled`.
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
    // The hub entry, only when this process is the hub (`role.json` or the `--role` dev
    // override). A node reads nothing and binds nothing here: the loopback surface below is the
    // whole process. A hub whose entry cannot bind is a startup error, never a silent downgrade.
    let _entry = match hub {
        Some(hub) => {
            let crate::hub::HubRuntime {
                auth,
                control_state,
                audit_index,
                ..
            } = hub;
            // The production hub entry is the group host: MCP doors, `/devices` preauth and
            // `/health` only. The public operator page and its sign-in/session/control routes
            // are retired; direct entry fixtures keep the legacy door through
            // `serve_entry_with_mcp`'s default operator mode.
            entry::serve_entry_with_mcp_mode(
                &config,
                auth,
                Some(control_state),
                bus,
                Some(audit_index),
                entry::mcp::McpWiring {
                    server: Some(server),
                    mesh: mesh_for_entry,
                },
                entry::EntryMode::GroupHost,
            )
            .await
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?
        }
        None => None,
    };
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

    // Observation leases end with the server (`observe.end` reason `server_stop`).
    crate::observe::shutdown_installed();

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

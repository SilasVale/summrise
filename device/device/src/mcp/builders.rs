//! `DeviceServer` construction, builders and accessors.
//!
//! Extracted from `mcp.rs` (seam group G12). These are inherent methods, so their
//! `DeviceServer::…` paths do not change with the module; the block is moved verbatim.

use std::sync::Arc;

use crate::capabilities::{browser, forward, memory, monitor, runs, terminal};
use crate::config::Config;
use crate::files_baseline::Baselines;
use crate::plugins::host::PluginHost;
use crate::restart;
use crate::store::Store;
use crate::txns::TxnRegistry;

use super::{Audit, DeviceServer};

impl DeviceServer {
    /// The live terminals, so the console's channel can follow one without a tool call per chunk.
    ///
    /// The registry is the same one every `terminal.*` tool uses, so a subscription reads exactly
    /// what a `terminal.read` would have answered — and the session's idle clock is refreshed by the
    /// same `read_wait`.
    pub(crate) fn terminal_registry(&self) -> Arc<terminal::PtyRegistry> {
        Arc::clone(&self.terminal)
    }

    /// The process's transaction registry, shared with the panel so a human's operations and a
    /// client's calls are records in the same store.
    #[cfg(test)]
    pub(crate) fn txns(&self) -> &Arc<TxnRegistry> {
        &self.txns
    }

    /// A server over a host loaded from `config.data`. Production builds its host once at boot and
    /// uses [`DeviceServer::new_with_plugins`]; tests use this constructor and keep the host private.
    #[cfg(test)]
    pub(crate) fn new(config: &Config, limits: terminal::Limits) -> DeviceServer {
        // Boot starts nothing: `start_all` is the device's call, after it has decided to serve. A
        // server built by a test (`console_server`, `restart_server`) gets an empty host.
        DeviceServer::new_with_plugins(config, limits, Arc::new(PluginHost::load(&config.data)))
    }

    /// The same server over a host the device already built, so boot loads the registry once.
    pub(crate) fn new_with_plugins(
        config: &Config,
        limits: terminal::Limits,
        plugins: Arc<PluginHost>,
    ) -> DeviceServer {
        let audit = Arc::new(Audit::new(&config.data));
        DeviceServer {
            files_root: config.files_root.clone(),
            files_shared_root: config.files_shared_root.clone(),
            store: Store::new(&config.install, &config.data, config.release()),
            release: config.release(),
            memory: Arc::new(memory::Memory::new(&config.data)),
            terminal: Arc::new(terminal::PtyRegistry::new(
                Store::new(&config.install, &config.data, config.release()),
                audit.write_lock(),
                limits,
            )),
            browser: Arc::new(browser::BrowserRegistry::new(&config.data, &config.install)),
            monitor: Arc::new(monitor::MonitorRegistry::new(&config.data)),
            forwards: Arc::new(forward::ForwardRegistry::new(&config.data)),
            runs: Arc::new(runs::Runs::new(&config.data, &config.files_root)),
            audit,
            txns: Arc::new(TxnRegistry::new("test")),
            nonces: crate::remote::NonceLog::new(),
            principal_replay: crate::principal::ReplayLog::new(),
            c1_verify: crate::remote::c1_verify_enabled(),
            supervised: config.supervised,
            restart: restart::none(),
            update_check: None,
            plugins,
            bus: None,
            baselines: Arc::new(Baselines::new()),
            revocations: crate::revocations::shared(&config.data),
        }
    }

    /// The one pinned revocation snapshot every door reads.
    pub(crate) fn revocations(&self) -> &Arc<crate::revocations::RevocationPin> {
        &self.revocations
    }

    /// Scope this process's transaction ids to the boot nonce minted at startup.
    ///
    /// [`DeviceServer::new_with_plugins`] builds a `test`-scoped registry so a bare test server has
    /// a deterministic id; the process passes the real nonce here before anything is served, so an
    /// id minted after a restart can never equal one a previous boot left in the audit tail.
    pub(crate) fn with_txn_boot(mut self, boot: &str) -> DeviceServer {
        self.txns = Arc::new(TxnRegistry::new(boot));
        self
    }

    /// Replace the plugin host with a scripted one. Tests only: boot passes the shared host through
    /// [`DeviceServer::new_with_plugins`].
    #[cfg(test)]
    pub(crate) fn with_plugins(mut self, plugins: Arc<PluginHost>) -> DeviceServer {
        self.plugins = plugins;
        self
    }

    /// Install the router's one restart hook. `new` defaults to "never restart", so a server built
    /// without a router (a test, a console handler fixture) is safe by default.
    pub(crate) fn with_restart(mut self, restart: restart::Hook) -> DeviceServer {
        self.restart = restart;
        self
    }

    /// Install the process's one update checker, which the console channel asks on a wake.
    pub(crate) fn with_update_check(
        mut self,
        checker: Option<Arc<crate::update_check::UpdateChecker>>,
    ) -> DeviceServer {
        self.update_check = checker;
        self
    }

    /// The checker this server asks when the console channel comes back, if the device has one.
    pub(crate) fn update_checker(&self) -> Option<&Arc<crate::update_check::UpdateChecker>> {
        self.update_check.as_ref()
    }

    /// The store, whose data directory holds what the facts report (the boot journal, the swap files).
    pub(crate) fn store(&self) -> &Store {
        &self.store
    }

    /// The grant nonces this device has admitted.
    pub(crate) fn nonces(&self) -> &crate::remote::NonceLog {
        &self.nonces
    }

    /// The one replay log shared by the MCP, mesh, ops and panel doors.
    pub(crate) fn principal_replay(&self) -> &crate::principal::ReplayLog {
        &self.principal_replay
    }

    /// Share the process's one holder-proof replay log across every door.
    pub(crate) fn with_principal_replay(
        mut self,
        replay: crate::principal::ReplayLog,
    ) -> DeviceServer {
        self.principal_replay = replay;
        self
    }

    /// Whether this build carries the principal credential at the real doors.
    pub(crate) fn c1_verify(&self) -> bool {
        self.c1_verify
    }

    /// Test-only override of `SUMMRISE_C1_VERIFY` (the process reads the env at construction).
    #[cfg(test)]
    pub(crate) fn with_c1_verify(mut self, enabled: bool) -> DeviceServer {
        self.c1_verify = enabled;
        self
    }

    /// Share the process's one audit with the panel, so a session the operator opens from the page
    /// lands in the same file as the calls an AI client makes.
    pub(crate) fn with_bus(mut self, bus: Option<Arc<summrise_bus::Bus>>) -> DeviceServer {
        self.bus = bus;
        self
    }

    /// The event journal this server publishes to, when one opened.
    pub(crate) fn bus(&self) -> Option<Arc<summrise_bus::Bus>> {
        self.bus.clone()
    }

    pub(crate) fn with_audit(mut self, audit: Arc<Audit>) -> DeviceServer {
        self.audit = audit;
        self
    }

    /// Share the router's one boot-scoped baseline store with this server, so a `files.write`
    /// capture and the panel's later read address the same in-memory record.
    pub(crate) fn with_baselines(mut self, baselines: Arc<Baselines>) -> DeviceServer {
        self.baselines = baselines;
        self
    }

    /// Share the process's one nonce log.
    ///
    /// The MCP service and the panel's frame route admit the same console grants; one log means one
    /// consent is one use whichever transport presented it.
    pub(crate) fn with_nonces(mut self, nonces: crate::remote::NonceLog) -> DeviceServer {
        self.nonces = nonces;
        self
    }
}

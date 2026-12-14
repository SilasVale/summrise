//! The terminal registry's core: the registry value, its constructors, the process-wide
//! attachments, the event publish and the sweeper start.
//!
//! Split out of `capabilities::terminal` as a pure move; the parent re-exports the registry
//! so `capabilities::terminal::PtyRegistry` keeps its path.

use super::*;

/// The device's terminal sessions: local pseudo-terminals, remote SSH shells and serial lines.
pub struct PtyRegistry {
    pub(super) sessions: Mutex<HashMap<SessionId, Session>>,
    /// The serial ports live sessions hold, keyed by the OS path (case-folded on Windows). A key is
    /// claimed before the port is opened and released when the session's backend drops, so `close`,
    /// the sweeper and a failed create all free it.
    pub(super) serial_ports: Arc<Mutex<HashMap<String, SessionId>>>,
    pub(super) next_number: AtomicU64,
    pub(super) store: Store,
    /// The SSH host-key pins, one store per device.
    pub(super) known_hosts: ssh::KnownHosts,
    /// The audit log's write lock: one lock serializes the state document's session rows with the
    /// audit's begin/end lines.
    pub(super) state_lock: Arc<tokio::sync::Mutex<()>>,
    pub(super) clock: Clock,
    pub(super) limits: Limits,
    /// The process's event bus, attached once the process has one. A registry without it is silent,
    /// which is what tests and standalone callers want.
    pub(super) bus: OnceLock<Arc<summrise_bus::Bus>>,
    /// The process's transaction registry and audit log, attached once by the MCP service. A
    /// standalone registry without them still closes sessions; it simply has no transactions to end.
    pub(super) txn_cleanup: OnceLock<Arc<TxnCleanup>>,
    /// The process's browser registry, attached once by the MCP service. A closed terminal session
    /// is the end of the MCP work session that owns broker contexts, so it releases those contexts.
    /// The reference is weak: this registry never keeps the browser (or a device) alive.
    pub(super) browser_cleanup:
        OnceLock<std::sync::Weak<crate::capabilities::browser::BrowserRegistry>>,
}

impl PtyRegistry {
    /// A registry writing session rows through `store`, serialized by `state_lock`, with `limits`.
    ///
    /// The production caller passes [`Limits::default`]; an in-process test can shorten the write
    /// bound without changing the wire.
    pub fn new(
        store: Store,
        state_lock: Arc<tokio::sync::Mutex<()>>,
        limits: Limits,
    ) -> PtyRegistry {
        PtyRegistry::with_clock(store, state_lock, system_clock(), limits)
    }

    /// The testable constructor: the clock and every cap are arguments.
    pub(crate) fn with_clock(
        store: Store,
        state_lock: Arc<tokio::sync::Mutex<()>>,
        clock: Clock,
        limits: Limits,
    ) -> PtyRegistry {
        PtyRegistry {
            known_hosts: ssh::KnownHosts::at(store.data_dir()),
            sessions: Mutex::new(HashMap::new()),
            serial_ports: Arc::new(Mutex::new(HashMap::new())),
            next_number: AtomicU64::new(1),
            store,
            state_lock,
            clock,
            limits,
            bus: OnceLock::new(),
            txn_cleanup: OnceLock::new(),
            browser_cleanup: OnceLock::new(),
        }
    }

    /// Attach the process's transaction registry and audit log. The first attach wins.
    pub(crate) fn attach_txn_cleanup(&self, txns: Arc<TxnRegistry>, audit: Arc<Audit>) {
        let _ = self.txn_cleanup.set(Arc::new(TxnCleanup { txns, audit }));
    }

    /// Attach the process's browser registry so closing a terminal session also releases the broker
    /// contexts that session owns. The first attach wins; the weak reference owns no browser.
    pub(crate) fn attach_browser_cleanup(
        &self,
        browser: Arc<crate::capabilities::browser::BrowserRegistry>,
    ) {
        let _ = self.browser_cleanup.set(Arc::downgrade(&browser));
    }

    /// Attach the process's event bus. The first attach wins; a second is ignored.
    pub fn attach_bus(&self, bus: Arc<summrise_bus::Bus>) {
        let _ = self.bus.set(bus);
    }

    /// Publish one event when a bus is attached. The journal's failure is not the call's failure:
    /// a session that opened is open even when its record could not be written.
    pub(super) fn publish(&self, kind: &str, payload: serde_json::Value) {
        if let Some(bus) = self.bus.get() {
            let _ = bus.publish(kind, payload);
        }
    }

    /// Whether `lock` is the lock this registry serializes state rows with.
    ///
    /// Test-only: the MCP server must hand the registry the audit log's lock, and a test names that
    /// invariant rather than trusting a call site.
    #[cfg(test)]
    pub(crate) fn shares_state_lock(&self, lock: &Arc<tokio::sync::Mutex<()>>) -> bool {
        Arc::ptr_eq(&self.state_lock, lock)
    }

    /// Start the idle sweeper and the one startup reconciliation.
    ///
    /// The task holds only a weak reference, so dropping the registry ends the task at its next tick
    /// instead of keeping the device (and its children) alive. A registry built outside a Tokio
    /// runtime gets no sweeper; the tests drive `sweep_idle` themselves.
    pub fn spawn_sweeper(self: &Arc<Self>) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            eprintln!(
                "summrise-device: no Tokio runtime; the terminal sweeper is not running in this process"
            );
            return;
        };
        let weak = Arc::downgrade(self);
        handle.spawn(async move {
            // A previous process may have left rows behind. Reconcile before the first sweep so a
            // reader of /api/state sees live sessions, not a dead run's.
            if let Some(registry) = weak.upgrade() {
                registry.reconcile_state().await;
            }
            let mut ticker = tokio::time::interval(Duration::from_millis(SWEEP_INTERVAL_MS));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                let Some(registry) = weak.upgrade() else {
                    break;
                };
                registry.sweep_idle().await;
            }
        });
    }
}

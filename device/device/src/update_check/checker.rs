//! The checker core: the one guard every trigger passes, the spacing and backoff it
//! enforces, and the types a caller names when it asks for a check.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use summrise_core::{State, UpdateCheckTrigger, UpdatePhase};
use tokio::task::JoinHandle;

use crate::store::Store;
use crate::update_source::UpdateSource;
use crate::updater::{UpdateConfig, UpdateError};

use super::probe::live_probe;

/// At most one check in this window, whichever trigger asked for it.
pub const CHECK_SPACING: Duration = Duration::from_secs(10 * 60);

/// After a failed probe, refuse every trigger for this long instead of retrying in a loop.
pub const FAILURE_BACKOFF: Duration = Duration::from_secs(30 * 60);

/// A console connection is a wake only after an absence longer than this. A channel that flaps
/// every few seconds is not a machine coming back from sleep.
pub const CHANNEL_AWAY: Duration = Duration::from_secs(5 * 60);

/// The clock the guard reads. Millisecond Unix time, like `state.json`.
pub(super) type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// The one decision a check makes, as a future: `Ok(())` when it staged and handed off (or found
/// nothing), the updater's own error when the probe failed.
pub(super) type ProbeFuture = Pin<Box<dyn Future<Output = Result<(), UpdateError>> + Send>>;

/// The probe: given the state snapshot the guard already read, decide and stage.
pub(super) type Probe = Arc<dyn Fn(State) -> ProbeFuture + Send + Sync>;

/// How one [`UpdateChecker::trigger`] ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckRun {
    /// A probe ran to completion.
    Ran,
    /// The probe failed; the failure backoff is now in force.
    Failed,
    /// Nothing was attempted, and why.
    Skipped(Skip),
}

/// Why a trigger did nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    /// Another check owns the slot.
    InFlight,
    /// The last check was less than [`CHECK_SPACING`] ago.
    Recent,
    /// The last probe failed less than [`FAILURE_BACKOFF`] ago.
    Backoff,
    /// An install or pointer switch is in progress.
    Install,
}

/// The guard's mutable state, held only across a decision, never across an await.
struct Guard {
    in_flight: bool,
    last_check_ms: Option<u64>,
    backoff_until_ms: Option<u64>,
    last_channel_connect_ms: Option<u64>,
}

/// The one way this device starts an update check.
pub struct UpdateChecker {
    store: Store,
    clock: Clock,
    probe: Probe,
    guard: Mutex<Guard>,
}

impl UpdateChecker {
    /// A checker over `store` that reads `clock` and asks `probe` to decide.
    pub fn new(store: Store, clock: Clock, probe: Probe) -> Self {
        // The spacing survives a restart: the last check is in the state document, not in this
        // process's memory. A service that crash-loops must not check once per loop.
        let last_check_ms = store
            .load()
            .ok()
            .and_then(|state| state.update.last_check)
            .map(|check| check.at_ms);
        Self {
            store,
            clock,
            probe,
            guard: Mutex::new(Guard {
                in_flight: false,
                last_check_ms,
                backoff_until_ms: None,
                last_channel_connect_ms: None,
            }),
        }
    }

    /// The production checker: the signed-document probe, the system clock, the device's own facts.
    pub fn production(
        store: Store,
        install: PathBuf,
        data: PathBuf,
        source: UpdateSource,
        cfg: UpdateConfig,
        supervised: bool,
        port: u16,
    ) -> Self {
        let clock: Clock = Arc::new(crate::update::now_ms);
        let probe = live_probe(install, data, source, cfg, supervised, port);
        Self::new(store, clock, probe)
    }

    /// The service-start trigger. The check is a task, not a delay in the start path: a mirror that
    /// takes minutes must not keep the device from serving.
    pub fn start(self: &Arc<Self>) -> JoinHandle<()> {
        let this = Arc::clone(self);
        tokio::spawn(async move {
            this.trigger(UpdateCheckTrigger::Start).await;
        })
    }

    /// Note a successful console connection and, if it is a wake, ask for a check.
    ///
    /// The first connection after a start is a wake (the process has no earlier connection to
    /// compare). Afterwards a connection is a wake only when the channel was away for more than
    /// [`CHANNEL_AWAY`]: a reconnect a second after a dropped socket is the network, not the machine
    /// coming back. The returned handle is the spawned check, for a test that wants to await it; the
    /// console drops it.
    pub fn note_channel_connected(self: &Arc<Self>) -> Option<JoinHandle<()>> {
        let now = (self.clock)();
        let wake = {
            let mut guard = self
                .guard
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let wake = match guard.last_channel_connect_ms {
                None => true,
                Some(last) => now.saturating_sub(last) > millis(CHANNEL_AWAY),
            };
            guard.last_channel_connect_ms = Some(now);
            wake
        };
        if !wake {
            return None;
        }
        let this = Arc::clone(self);
        Some(tokio::spawn(async move {
            this.trigger(UpdateCheckTrigger::Channel).await;
        }))
    }

    /// The one entry point every trigger uses.
    pub async fn trigger(&self, trigger: UpdateCheckTrigger) -> CheckRun {
        let now = (self.clock)();
        {
            let mut guard = self
                .guard
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if guard.in_flight {
                return CheckRun::Skipped(Skip::InFlight);
            }
            if guard.backoff_until_ms.is_some_and(|until| now < until) {
                return CheckRun::Skipped(Skip::Backoff);
            }
            if guard
                .last_check_ms
                .is_some_and(|last| now < last.saturating_add(millis(CHECK_SPACING)))
            {
                return CheckRun::Skipped(Skip::Recent);
            }
            guard.in_flight = true;
        }

        // The state carries the facts the decision needs — the version this device runs and the
        // artifacts it rolled back. A state that cannot be read is not a check that found nothing:
        // staging without the rollback memory is the bypass the review called I3, so this fails and
        // takes the backoff rather than guessing at a decision on a fact the device does not have.
        let state = match self.store.load() {
            Ok(state) => state,
            Err(error) => {
                eprintln!(
                    "summrise-device: update check ({}) skipped: cannot read the state: {error}",
                    trigger.as_str()
                );
                self.finish_failure();
                return CheckRun::Failed;
            }
        };
        if state.update.phase != UpdatePhase::Idle {
            self.guard
                .lock()
                .expect("the update guard is not poisoned")
                .in_flight = false;
            return CheckRun::Skipped(Skip::Install);
        }

        // The attempt is recorded before the network, not after: an update that exits the process
        // (a supervised pointer move) must still leave the line that says it checked.
        {
            let mut guard = self
                .guard
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.last_check_ms = Some(now);
        }
        if let Err(error) = self.store.record_update_check(now, trigger) {
            eprintln!("summrise-device: cannot record the update check: {error}");
        }

        match (self.probe)(state).await {
            Ok(()) => {
                let mut guard = self
                    .guard
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.in_flight = false;
                guard.backoff_until_ms = None;
                CheckRun::Ran
            }
            Err(error) => {
                eprintln!(
                    "summrise-device: update check ({}): {error}",
                    trigger.as_str()
                );
                self.finish_failure();
                CheckRun::Failed
            }
        }
    }

    /// Release the slot and start the failure backoff.
    fn finish_failure(&self) {
        let now = (self.clock)();
        let mut guard = self
            .guard
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.in_flight = false;
        guard.backoff_until_ms = Some(now.saturating_add(millis(FAILURE_BACKOFF)));
    }
}

/// Milliseconds in a duration, saturating rather than panicking on an absurd value.
fn millis(duration: Duration) -> u64 {
    duration.as_millis().try_into().unwrap_or(u64::MAX)
}

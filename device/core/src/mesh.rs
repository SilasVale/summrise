//! The mesh path (design §5.2): direct when the punch works, one relay when it does not.
//!
//! A [`Path`] is the decision half of the mesh — which route tool traffic takes, and what to do when
//! it dies. It opens no socket and reads no clock: the caller feeds it [`PathEvent`]s and the
//! instant of each one, and it answers with [`PathAction`]s. That is what makes the fallback a
//! decision instead of a race: the state machine names when the punch starts, how long it may take,
//! and exactly which failure hands over to the relay.
//!
//! ```text
//! Idle --Start--> Rendezvous --Candidates{fresh}--> Punching --PunchOpen--> Direct
//!                      |                              |
//!                      | deadline                     | deadline / PunchFailed
//!                      v                              v
//!                    Relayed <---------------------- Relayed
//!                      |
//!                      | RelayOpen -> (relay usable) | RelayClosed (and DirectClosed from Direct)
//!                      v
//!                  Rendezvous --...--> Closed (sixth close: GiveUp)
//! ```
//!
//! Three things the diagram does not show:
//!
//! - **One timeout, two reasons.** [`Path::new`] takes one timeout. It bounds both the wait for
//!   candidates ([`RelayReason::RendezvousTimeout`]) and the punch
//!   ([`RelayReason::PunchTimeout`]), so a punch cannot be configured to outlive its own fallback.
//! - **A retry has no timer until it is started.** A close moves the path back to `Rendezvous` and
//!   answers [`PathAction::Retry`] with the backoff. The caller waits, then sends
//!   [`PathEvent::Start`]; that is the instant the next rendezvous timer is armed. Starting it at
//!   the close instead would spend the timeout during the backoff, and attempts 4 and 5 (8 s and
//!   16 s of wait) would time out before a candidate could arrive.
//! - **Retries are consecutive, not lifetime.** A close counts toward the six-close budget, but a
//!   path that was usable for `stable_window_ms` starts the count over before the close is counted:
//!   a path that worked for a minute and then drops is retry 1, not retry 7. A path that flaps six
//!   times inside the window still gives up.
//!
//! `Start` is accepted in `Idle` and `Rendezvous` only: starting from a live `Direct` or `Relayed`
//! path would tear down a working route on a stray event. [`PathState::Closed`] is terminal — once
//! the budget is gone, no event revives the path.

use std::fmt;

const MAX_ATTEMPTS: u8 = 5;
const BACKOFF_BASE_MS: u64 = 1_000;
const BACKOFF_CAP_MS: u64 = 60_000;

/// Where a path is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathState {
    /// Nothing has been asked for yet.
    Idle,
    /// Waiting for the peer's candidates from the rendezvous.
    Rendezvous,
    /// Candidates arrived; the punch is running under a deadline.
    Punching,
    /// The punch worked; tool traffic goes peer to peer.
    Direct,
    /// No direct path could be established; tool traffic goes through the relay.
    Relayed,
    /// Too many paths have closed; the path is finished and no event revives it.
    Closed,
}

/// Something the mesh observed, fed to [`Path::apply`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathEvent {
    /// Begin (or restart) looking for the peer.
    Start,
    /// The rendezvous returned the peer's addresses.
    Candidates {
        /// Whether the addresses are new enough to punch. A stale answer asks for a backoff
        /// instead of spending a punch on an address the rendezvous already knows is old.
        fresh: bool,
    },
    /// The punch was confirmed from the peer's address.
    PunchOpen,
    /// The punch failed before its deadline.
    PunchFailed,
    /// The direct connection closed after it had been in use.
    DirectClosed,
    /// The relay channel is established: the two ends have authenticated each other and the path can
    /// carry a frame. **THIS, not the order to use the relay, is when the relay becomes usable**, so it
    /// is the instant the stable-window rule measures from.
    RelayOpen,
    /// The relay connection closed after it had been in use.
    RelayClosed,
    /// The caller's clock reached `now_ms`.
    Tick {
        /// The instant of the tick, on the same clock as [`Path::apply`]'s `now_ms`.
        now_ms: u64,
    },
}

/// What the caller should do next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathAction {
    /// Ask the rendezvous for the peer's current candidates.
    RequestRendezvous,
    /// Run a punch, and treat it as failed at `deadline_ms`.
    StartPunch {
        /// The punch's deadline, on the same clock as [`Path::apply`]'s `now_ms`.
        deadline_ms: u64,
    },
    /// Carry traffic on the direct connection.
    UseDirect,
    /// Carry traffic through the relay, for `reason`.
    UseRelay {
        /// Why direct stopped being an option.
        reason: RelayReason,
    },
    /// Wait `after_ms`, then send [`PathEvent::Start`] to arm the next rendezvous timer.
    Retry {
        /// The backoff for this attempt, from [`backoff`].
        after_ms: u64,
        /// The path's close count since the last stable window: 1 for the first retry, 0 before any
        /// close.
        attempt: u8,
    },
    /// Stop trying, and say why.
    GiveUp {
        /// Why the path is finished.
        reason: GiveUpReason,
        /// The close count that exhausted the budget.
        attempt: u8,
    },
}

/// Why the relay became the path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelayReason {
    /// The punch reported a failure before its deadline.
    PunchFailed,
    /// The punch did not open by its deadline.
    PunchTimeout,
    /// Candidates did not arrive before the rendezvous deadline.
    RendezvousTimeout,
}

/// Why the path gave up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GiveUpReason {
    /// The path closed more times than the retry budget allows.
    AttemptsExhausted,
}

impl fmt::Display for RelayReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RelayReason::PunchFailed => write!(f, "the punch failed"),
            RelayReason::PunchTimeout => write!(f, "the punch timed out"),
            RelayReason::RendezvousTimeout => write!(f, "the rendezvous timed out"),
        }
    }
}

impl fmt::Display for GiveUpReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GiveUpReason::AttemptsExhausted => write!(f, "too many path closes"),
        }
    }
}

/// One peer path's decisions.
///
/// Create one per peer the mesh is trying to reach. The type owns no connection: the actions it
/// returns are the mesh's orders, and the events it accepts are what the mesh already observed.
///
/// A [`PathAction::Retry`] is not immediate. The caller must wait its `after_ms`, then send
/// [`PathEvent::Start`]; the retry itself arms no timer, which is how the backoff stays outside the
/// rendezvous timeout budget. Every other order can be applied as soon as it is returned.
#[derive(Clone, Debug)]
pub struct Path {
    state: PathState,
    /// The one timeout: used for the rendezvous wait and for the punch.
    timeout_ms: u64,
    /// How long a usable path must stay up before a close resets the retry count.
    stable_window_ms: u64,
    /// When the current rendezvous or punch expires; `None` while no timer is running.
    deadline_ms: Option<u64>,
    /// When the path became usable, if it has; `None` while no direct or relay path is up.
    connected_at_ms: Option<u64>,
    /// How many paths have closed since the last stable window.
    attempts: u8,
}

impl Path {
    /// A path in [`PathState::Idle`].
    ///
    /// `punch_timeout_ms` bounds both the wait for candidates and the punch itself (the design's
    /// "one timer, two reasons"). `stable_window_ms` is how long a usable direct or relay path must
    /// stay up before a close resets the retry count; a path that closes sooner accumulates
    /// attempts and gives up on the sixth. Both are the caller's values, not constants here, so the
    /// device and the tests can run the same machine on different budgets.
    pub fn new(punch_timeout_ms: u64, stable_window_ms: u64) -> Self {
        Self {
            state: PathState::Idle,
            timeout_ms: punch_timeout_ms,
            stable_window_ms,
            deadline_ms: None,
            connected_at_ms: None,
            attempts: 0,
        }
    }

    /// The path's current state.
    pub fn state(&self) -> PathState {
        self.state
    }

    /// Apply one event and return the orders it produces, if any.
    ///
    /// `now_ms` is the instant the event is applied; it arms the deadline when a rendezvous or a
    /// punch begins, records the instant a path becomes usable (`PunchOpen`, or a relay fallback
    /// after a punch), and measures a close against `stable_window_ms`. A [`PathEvent::Tick`]
    /// carries its own instant in the event, and that is the one compared to the deadline. The
    /// module reads no clock of its own, so the same events and instants always produce the same
    /// actions.
    ///
    /// An event that is not an edge out of the current state returns an empty vector and changes
    /// nothing. [`PathState::Closed`] ignores every event.
    pub fn apply(&mut self, event: PathEvent, now_ms: u64) -> Vec<PathAction> {
        if self.state == PathState::Closed {
            return Vec::new();
        }

        match event {
            PathEvent::Start => {
                if !matches!(self.state, PathState::Idle | PathState::Rendezvous) {
                    return Vec::new();
                }
                self.begin_rendezvous(now_ms);
                vec![PathAction::RequestRendezvous]
            }
            PathEvent::Candidates { fresh: true } => {
                if self.state != PathState::Rendezvous {
                    return Vec::new();
                }
                let deadline_ms = now_ms.saturating_add(self.timeout_ms);
                self.state = PathState::Punching;
                self.deadline_ms = Some(deadline_ms);
                self.connected_at_ms = None;
                vec![PathAction::StartPunch { deadline_ms }]
            }
            PathEvent::Candidates { fresh: false } => {
                if self.state != PathState::Rendezvous {
                    return Vec::new();
                }
                vec![PathAction::Retry {
                    after_ms: backoff(self.attempts),
                    attempt: self.attempts,
                }]
            }
            PathEvent::PunchOpen => {
                if self.state != PathState::Punching {
                    return Vec::new();
                }
                self.state = PathState::Direct;
                self.deadline_ms = None;
                self.connected_at_ms = Some(now_ms);
                vec![PathAction::UseDirect]
            }
            PathEvent::PunchFailed => {
                if self.state != PathState::Punching {
                    return Vec::new();
                }
                self.use_relay(RelayReason::PunchFailed, now_ms)
            }
            PathEvent::DirectClosed => {
                if self.state != PathState::Direct {
                    return Vec::new();
                }
                self.after_close(now_ms)
            }
            PathEvent::RelayOpen => {
                // Only a path already handed to the relay can open. The instant matters: it is what a
                // later `RelayClosed` measures the stable window against.
                if self.state == PathState::Relayed {
                    self.connected_at_ms = Some(now_ms);
                }
                Vec::new()
            }
            PathEvent::RelayClosed => {
                if self.state != PathState::Relayed {
                    return Vec::new();
                }
                self.after_close(now_ms)
            }
            PathEvent::Tick { now_ms } => self.tick(now_ms),
        }
    }

    /// Enter `Rendezvous` and arm the one timer from `now_ms`.
    fn begin_rendezvous(&mut self, now_ms: u64) {
        self.state = PathState::Rendezvous;
        self.deadline_ms = Some(now_ms.saturating_add(self.timeout_ms));
        self.connected_at_ms = None;
    }

    /// The current rendezvous or punch expired, if it has a timer and the timer is due.
    fn tick(&mut self, now_ms: u64) -> Vec<PathAction> {
        let reason = match self.state {
            PathState::Rendezvous => RelayReason::RendezvousTimeout,
            PathState::Punching => RelayReason::PunchTimeout,
            // Direct and Relayed have no deadline; a tick cannot move them.
            _ => return Vec::new(),
        };

        match self.deadline_ms {
            Some(deadline_ms) if now_ms >= deadline_ms => self.use_relay(reason, now_ms),
            _ => Vec::new(),
        }
    }

    /// Hand the path to the relay, for `reason`.
    ///
    /// **ORDERING THE RELAY IS NOT OPENING IT.** The channel may never come up (a dead relay, a pair
    /// timeout), so there is no connected instant here; the caller emits [`PathEvent::RelayOpen`] when
    /// the channel is actually established, and that is what arms the stable-window rule. Without this
    /// split a dead relay counted as a path that had been up for the whole wait before its close, which
    /// reset the retry budget and made the budget effectively infinite for a caller willing to wait.
    fn use_relay(&mut self, reason: RelayReason, now_ms: u64) -> Vec<PathAction> {
        let _ = now_ms;
        self.state = PathState::Relayed;
        self.deadline_ms = None;
        self.connected_at_ms = None;
        vec![PathAction::UseRelay { reason }]
    }

    /// A direct or relay path closed: retry with the backoff, or give up on the sixth consecutive
    /// close.
    ///
    /// A path that was usable for at least `stable_window_ms` has its count reset before this close
    /// is counted, so a long-lived path that drops is retry 1. A rendezvous timeout never set
    /// `connected_at_ms`, so a relay close after one cannot look stable.
    ///
    /// The retry enters `Rendezvous` with **no** timer: the caller waits `Retry::after_ms`, then
    /// sends `Start`, which arms the rendezvous deadline. See the module docs for why the backoff
    /// must not be spent inside the timeout.
    fn after_close(&mut self, now_ms: u64) -> Vec<PathAction> {
        let was_stable = self.connected_at_ms.is_some_and(|connected_at_ms| {
            now_ms.saturating_sub(connected_at_ms) >= self.stable_window_ms
        });
        if was_stable {
            self.attempts = 0;
        }
        self.connected_at_ms = None;
        self.deadline_ms = None;
        self.attempts = self.attempts.saturating_add(1);

        if self.attempts > MAX_ATTEMPTS {
            self.state = PathState::Closed;
            vec![PathAction::GiveUp {
                reason: GiveUpReason::AttemptsExhausted,
                attempt: self.attempts,
            }]
        } else {
            self.state = PathState::Rendezvous;
            vec![PathAction::Retry {
                after_ms: backoff(self.attempts),
                attempt: self.attempts,
            }]
        }
    }
}

/// The wait before retry number `attempt`: 1 s, 2 s, 4 s, 8 s, 16 s, 32 s, then the 60 s cap.
///
/// The sequence is monotonic and never exceeds the 60 s cap. Attempt 0 — no path has closed
/// yet, which a stale candidate answer can produce at the first rendezvous — gets the base delay.
/// The doubling is saturating, so no `attempt` value can overflow or panic.
pub fn backoff(attempt: u8) -> u64 {
    let mut delay_ms = BACKOFF_BASE_MS;
    for _ in 1..attempt {
        delay_ms = delay_ms.saturating_mul(2).min(BACKOFF_CAP_MS);
    }
    delay_ms
}

#[cfg(test)]
mod tests;

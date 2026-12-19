//! The live-run state vocabulary: the executor-confirmed state, one accepted run, the critical
//! section that holds them and the store handle callers share.
//!
//! Extracted from `runs_live.rs`; the parent re-exports the public(crate) names so
//! `crate::runs_live::…` paths stay unchanged. Members the sibling `store` and `page` modules
//! touch are `pub(super)`: a child module cannot reach another child's private items.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::runs_dedupe::DedupeLog;

/// The executor-confirmed state of a live run.
///
/// `Unknown` is the honest answer when a terminal outcome cannot be confirmed: it is never a
/// success, never empty and never "stopped", and it carries no fabricated exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunState {
    Accepted,
    Running,
    Succeeded(i32),
    Failed(i32),
    TimedOut,
    Signalled,
    Cancelled,
    Unknown,
}

impl RunState {
    /// The wire spelling of this state.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            RunState::Accepted => "accepted",
            RunState::Running => "running",
            RunState::Succeeded(_) => "succeeded",
            RunState::Failed(_) => "failed",
            RunState::TimedOut => "timed_out",
            RunState::Signalled => "signalled",
            RunState::Cancelled => "cancelled",
            RunState::Unknown => "unknown",
        }
    }

    /// Whether the executor actually confirmed the run finished. `Unknown` is deliberately not
    /// terminal: no finish time may be invented for it.
    pub(super) fn is_confirmed_terminal(self) -> bool {
        matches!(
            self,
            RunState::Succeeded(_)
                | RunState::Failed(_)
                | RunState::TimedOut
                | RunState::Signalled
                | RunState::Cancelled
        )
    }
}
/// One accepted run.
///
/// No `Debug` derive: a derived formatter would print the canonical request and captured output
/// bytes, and letting this value reach an error sentence would leak them.
pub(crate) struct LiveRun {
    pub id: String,
    pub key: Option<String>,
    pub request: String,
    pub state: RunState,
    pub output: Vec<u8>,
    pub output_truncated: bool,
    pub started_at_ms: u64,
    pub finished_at_ms: Option<u64>,
    /// Absolute byte offset in the full output stream of `output[0]`. This is an internal cursor
    /// base: when the bounded window slides, a cursor older than this is `pruned`, not an empty
    /// page. It is not part of the public contract.
    pub(super) output_base: u64,
}
/// Everything one critical section protects. Holding the live runs and the private ledger behind
/// a single `Mutex` makes an accept (or a remove) one atomic step: a live reservation and its
/// durable row can never disagree when two callers race.
pub(super) struct LiveState {
    pub(super) runs: VecDeque<LiveRun>,
    /// `None` for the deliberately in-memory `new()` store; `Some` for a durable `load()`.
    pub(super) log: Option<DedupeLog>,
    /// False only when a durable `load` failed or a later write failed. `new()` is not broken:
    /// its in-memory-only mode is an intentional test seam, not an unavailable store.
    pub(super) store_ok: bool,
    /// Bumped on every accept, state change, output append and removal so an observer can park on
    /// the watch instead of polling the store.
    pub(super) changes: tokio::sync::watch::Sender<u64>,
}

/// One read-only observation of a live run: its confirmed state and the newest output tail.
#[derive(Clone, Debug)]
pub(crate) struct RunObserve {
    pub(crate) state: &'static str,
    pub(crate) tail: String,
    pub(crate) total_bytes: u64,
    pub(crate) truncated: bool,
}

/// A bounded live-run store with an optional durable key ledger. The entries are
/// insertion-ordered; a small `VecDeque` keeps FIFO eviction deterministic without a new
/// dependency, and key lookups are linear over at most [`LIVE_MAX_RUNS`] entries. A poisoned lock
/// is recovered rather than allowed to hide corrupt shared state: the critical section only
/// touches this one collection.
pub(crate) struct LiveRuns {
    pub(super) inner: Mutex<LiveState>,
}

/// Wall-clock milliseconds since the Unix epoch, used only for the two honest timestamps.
pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

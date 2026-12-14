//! Boot-scoped, bounded store of accepted runs with an optional private durable key ledger.
//!
//! A live run is the executor's own record of a command it accepted: the canonical request it
//! agreed to, the state it can actually confirm, and a bounded window of captured output. The
//! live runs stay in memory for one device process's boot; `LiveRuns::load` additionally opens
//! `<data>`'s bounded dedupe ledger so a lost-response retry after a restart replays the original
//! id instead of spawning a second process. `LiveRuns::new` remains in-memory only for tests.
//! There is deliberately no global or `OnceLock` instance, no logging, and no id, path, output
//! byte or request inside an error or `Debug` sentence. Shared owners hold the store in an `Arc`.
//!
//! Task 1 lands the store before its callers (the `Runs` lifecycle, idempotency, accept and status
//! tools). Until those callers land, only the tests construct these items, so the whole module is
//! dead code in a production build and this allowance remains necessary.
#![allow(dead_code)]

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::runs_dedupe::DedupeLog;

mod page;
mod store;

pub(crate) use page::{StatusPage, LIVE_MAX_OUTPUT_BYTES, LIVE_MAX_STATUS_PAGE};

/// The most live runs retained per boot. Beyond this the oldest accepted run is evicted first.
pub(crate) const LIVE_MAX_RUNS: usize = 64;

/// The most bytes an idempotency key may have. A longer key is refused whole — never truncated,
/// never stored. Measured in bytes, not characters.
pub(crate) const LIVE_MAX_KEY_BYTES: usize = 128;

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
    fn is_confirmed_terminal(self) -> bool {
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
    output_base: u64,
}

/// The typed result of presenting a key at accept time. No variant carries the request, the
/// output, a host path or a secret, so none can leak through a formatted error.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum AcceptOutcome {
    /// A new run was recorded with this id.
    New(String),
    /// The same key and identical canonical request were already accepted under this id.
    Replay(String),
    /// This key was already accepted for a different canonical request.
    Conflict,
    /// The key exceeded [`LIVE_MAX_KEY_BYTES`]; nothing was recorded.
    InvalidKey,
    /// The private durable ledger could not be opened or written; nothing was recorded. This
    /// variant carries no data — no path, key or request can leak through a formatted error.
    StoreUnavailable,
}

/// Everything one critical section protects. Holding the live runs and the private ledger behind
/// a single `Mutex` makes an accept (or a remove) one atomic step: a live reservation and its
/// durable row can never disagree when two callers race.
struct LiveState {
    runs: VecDeque<LiveRun>,
    /// `None` for the deliberately in-memory `new()` store; `Some` for a durable `load()`.
    log: Option<DedupeLog>,
    /// False only when a durable `load` failed or a later write failed. `new()` is not broken:
    /// its in-memory-only mode is an intentional test seam, not an unavailable store.
    store_ok: bool,
}

/// A bounded live-run store with an optional durable key ledger. The entries are
/// insertion-ordered; a small `VecDeque` keeps FIFO eviction deterministic without a new
/// dependency, and key lookups are linear over at most [`LIVE_MAX_RUNS`] entries. A poisoned lock
/// is recovered rather than allowed to hide corrupt shared state: the critical section only
/// touches this one collection.
pub(crate) struct LiveRuns {
    inner: Mutex<LiveState>,
}

/// Wall-clock milliseconds since the Unix epoch, used only for the two honest timestamps.
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

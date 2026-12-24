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

mod page;
mod state;
mod store;
pub(crate) mod text;

pub(crate) use page::{StatusPage, LIVE_MAX_OUTPUT_BYTES, LIVE_MAX_STATUS_PAGE};
use state::{now_ms, LiveState};
pub(crate) use state::{LiveRun, LiveRuns, RunObserve, RunState};

/// The most live runs retained per boot. Beyond this the oldest accepted run is evicted first.
pub(crate) const LIVE_MAX_RUNS: usize = 64;

/// The most bytes an idempotency key may have. A longer key is refused whole — never truncated,
/// never stored. Measured in bytes, not characters.
pub(crate) const LIVE_MAX_KEY_BYTES: usize = 128;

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

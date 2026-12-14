//! The one state document: `<data>/state.json`, written atomically and only by this process.
//!
//! `summrise-core` owns the document's shape; this module owns its storage. The two rules that make
//! the file trustworthy are both here: an absent file is a fresh document rather than an error, and
//! a write is a random `.tmp` + fsync + rename that a reader can never catch half-done.

mod audit;
mod construct;
mod document;
mod ingest;
mod model;
mod tail;
mod time;

#[cfg(test)]
mod tests;

pub(crate) use audit::{
    append_update_event, record_force_reinstall, UpdateEvent, UpdateEventName, UpdateEventOutcome,
};
pub use construct::baseline_exe_for;
pub(crate) use construct::{read_pointer, PointerVersion};
pub use ingest::spawn_swap_result_watcher;
use model::is_sha256_hex;
pub use model::{
    Store, StoreError, BASELINE_EXE, CURRENT_POINTER, PREVIOUS_POINTER, REPAIR_LOG_FILE,
    STATE_FILE, SWAP_REQUEST_FILE, SWAP_RESULT_FILE, VERSIONS_DIR, VERSION_SIDECAR,
};
pub use tail::EVENT_TAIL;
pub(crate) use time::format_utc;
use time::{now_ms, now_rfc3339};

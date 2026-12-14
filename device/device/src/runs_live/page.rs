//! The bounded status page: one live run's retained output window, the cursor rules that make a
//! stale cursor honest, and the page ceilings.
//!
//! Extracted from `runs_live.rs`; the parent re-exports the page type and the two ceilings so
//! `crate::runs_live::…` paths stay unchanged.

use super::{LiveRun, RunState};

/// The most output bytes retained for one live run. Bytes beyond this window are cut and the run
/// is flagged `output_truncated`; nothing is ever spilled to disk.
pub(crate) const LIVE_MAX_OUTPUT_BYTES: usize = 64 * 1024;

/// The most bytes one status page returns to a caller.
pub(crate) const LIVE_MAX_STATUS_PAGE: usize = 64 * 1024;

/// A bounded view of one live run.
///
/// No `Debug` derive: `output` holds captured bytes that must not reach an error sentence.
pub(crate) struct StatusPage {
    pub state: RunState,
    pub output: Vec<u8>,
    pub cursor: u64,
    pub next_cursor: Option<u64>,
    pub truncated: bool,
    pub pruned: bool,
}

/// Build one bounded page from a retained run. Kept as a pure function so the cursor and
/// `next_cursor` rules are testable independently of the fixed 64 KiB page constant.
pub(super) fn build_page(run: &LiveRun, cursor: u64, page_cap: usize) -> StatusPage {
    let base = run.output_base;
    let retained = run.output.len();
    // A cursor older than the retained window is pruned, not an empty page. The bytes still
    // present are returned from the window's start so the caller can resume from next_cursor.
    let pruned = cursor < base;
    let offset = (cursor.saturating_sub(base)) as usize;
    let offset = offset.min(retained);
    let stop = offset.saturating_add(page_cap).min(retained);
    let output = run.output[offset..stop].to_vec();
    let next_cursor = if stop < retained {
        Some(base.saturating_add(stop as u64))
    } else {
        None
    };
    StatusPage {
        state: run.state,
        output,
        cursor,
        next_cursor,
        truncated: run.output_truncated,
        pruned,
    }
}

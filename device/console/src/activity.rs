//! The live activity in words: one sentence per event.
//!
//! The audit index records codes — a tool name, a status, an error kind — because it is a file a
//! machine reads. A person watching the console needs language, and the wording has to be the
//! console's, not the page's: two pages that say two different things about one call is how a
//! dashboard starts lying. Every event the live stream carries therefore gets its `sentence` here.
//!
//! Nothing in this module invents an event: it describes the call the console just proxied, from
//! that call's own arguments. When a call names no arguments it says less rather than guessing, and
//! when a tool has no template yet it says `Used \`tool.name\`` instead of pretending to know what
//! the tool did.
//!
//! It also hosts the Ops merge substrate (master §4.3): device record/journal rows and console
//! activity rows are joined on `trace.call` **per call** (or on `boot.seq`, heartbeat step, frame
//! id where there is no call), deduplicated at ingestion, and ordered by `(source_rank, seq)` with
//! `at_ms` only as a tie inside one source. Every returned row is a real input row; a begin/end
//! pair collapses into one row and an end with no begin is not turned into an outcome row.

mod describe;

pub(crate) use describe::{describe, line_sentence};

mod detail;

pub(crate) use detail::detail;

mod merge;

// M0-T4 wires this Ops substrate door; a router-free lib build sees the re-exports unused.
#[allow(unused_imports)]
pub(crate) use merge::{
    merge_rows, order_key, sort_merged, DedupKey, MergeOutcome, MergeRow, Provenance, RowSource,
};

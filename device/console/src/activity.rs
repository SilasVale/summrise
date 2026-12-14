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
//! The Ops merge substrate (master §4.3) lives in [`merge`] and is re-exported here, so every
//! `crate::activity::…` path over it still resolves.

mod merge;

// The merge substrate's paths stay `crate::activity::…`: the re-export is the public surface even
// while a name has no caller outside its own module yet.
#[allow(unused_imports)]
pub(crate) use merge::{
    merge_rows, order_key, sort_merged, DedupKey, MergeOutcome, MergeRow, Provenance, RowSource,
};

mod sentence;

pub(crate) use sentence::{describe, line_sentence};

mod detail;

pub(crate) use detail::detail;

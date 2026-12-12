//! The session's document, rendered by the device at `/activity`.
//!
//! The page is one session's work, not the machine's audit window: the goal is the title, that
//! session's transactions are the ledger, and everything else — the machine-scope and unreceipted
//! transactions, the rows with no transaction — sits in a collapsed secondary
//! section. The machine-wide counts are the header's quiet subtitle, and the call-by-call transcript
//! is a second collapsed disclosure. The selection rule decides which session
//! the document is about; the view script still groups and counts nothing: every row carries the
//! group, status, turn and label this module decided, and the script only filters, follows and
//! expands a run through `/api/runs/:id`.
//!
//! The audit writes two lines per call, `begin` and `end`, under one `id`. An `end` whose `begin` is
//! outside the bounded window is still a fact — the call ended — so it becomes an `unknown` row with
//! the outcome the line wrote, exactly as the old transcript's addition of a lone `end` did. A
//! `begin` whose `end` has not arrived is a running row; the page does not invent an outcome for it.

#[cfg(test)]
use maud::{html, Markup, PreEscaped, DOCTYPE};
use serde_json::Value;

#[cfg(test)]
use crate::panel;

mod page;
#[cfg(test)]
mod render;
mod rows;

#[cfg(test)]
pub(crate) use page::cursor_string;
pub(crate) use page::{page_of, parse_cursor, DEFAULT_LIMIT, MAX_ROWS};
#[cfg(test)]
pub(crate) use render::*;
// `group_counts` is used inside `page` only; keeping the re-export preserves the old
// `crate::activity::group_counts` path.
#[allow(unused_imports)]
pub(crate) use page::group_counts;
pub(crate) use rows::{rows, ActivityPage, ActivityRowActor, GroupCounts};
// The row type is named by this module's tests only now; keeping the re-export under cfg(test)
// preserves the old `crate::activity::ActivityRow` path where it is still used.
#[cfg(test)]
pub(crate) use rows::ActivityRow;
// These two were `crate::activity` items before the row model moved into `rows`; nothing in the
// crate names them through this module now, but keeping the re-export preserves the old paths.
#[allow(unused_imports)]
pub(crate) use rows::{tool_verb, GroupTally};

#[cfg(test)]
use rows::{activity_row, canonical_call_record, canonical_orphan_record, text, SEQ_STRIDE};

/// The break between two turns, in milliseconds: the old transcript's `8000`, unchanged.
const TURN_BREAK_MS: u64 = 8_000;

/// The newest audit lines the transcript reads: the panel's bound, so the two surfaces of the same
/// machine cannot disagree about how much of the record they show.
#[cfg(test)]
const AUDIT_LINES: usize = panel::TIMELINE_LINES;

/// The closed empty-state vocabulary (master design §9): exactly E1–E7. There is no eighth key:
/// a state with no key here is a banner, not an empty state, and clients must not invent one.
#[allow(dead_code)] // Canonical vocabulary consumed by the M0-T2/T3/T5 lanes, not by this module.
pub(crate) const EMPTY_STATE_KEYS: [(&str, &str); 7] = [
    ("E1", "no-calls"),
    ("E2", "host-reported-only"),
    ("E3", "record-unreadable"),
    ("E4", "cap-reached"),
    ("E5", "filter-empty"),
    ("E6", "no-managed-chrome"),
    ("E7", "no-session"),
];

/// The renderer hint's closed set (master §4.2): exactly 10 `ui_card` values. `all` is a *filter*
/// preset, not a card, and `agent` is not a canonical `kind`.
#[allow(dead_code)] // Closed renderer vocabulary consumed by the M0-T5 card lane.
pub(crate) const UI_CARDS: [&str; 10] = [
    "agent_step",
    "browser",
    "screenshot",
    "terminal",
    "file_diff",
    "screen_op",
    "file_op",
    "release_ci",
    "approval",
    "decision",
];

/// The source-labelling closed set (master §4.1): `recorded` outranks the rest for truth.
#[allow(dead_code)] // Closed source vocabulary consumed by the console merge lane.
pub(crate) const LIFECYCLES: [&str; 3] = ["recorded", "reported", "relayed"];

/// The server-derived renderer hint for a tool family. Device-recorded rows are `recorded`; a
/// client never derives a card from arguments. An unrecognised tool is the conservative
/// `agent_step` card rather than a guessed family.
#[allow(dead_code)] // Closed hint kept for the M0-T5 card renderer; device rows stay byte-identical.
pub(crate) fn ui_card_for_tool(tool: &str) -> &'static str {
    match tool {
        "browser.open" | "browser.navigate" | "browser.action" | "browser.close" => "browser",
        "screen.capture" => "screenshot",
        "runs.exec" | "runs.get" | "runs.list" | "terminal.create" | "terminal.write"
        | "terminal.read" | "terminal.close" | "terminal.open" | "terminal.goal" => "terminal",
        "files.diff" => "file_diff",
        "files.read" | "files.write" | "files.list" | "files.mkdir" => "file_op",
        "release.promote" | "release.publish" => "release_ci",
        "approval.request" => "approval",
        "approval.decide" => "decision",
        _ => "agent_step",
    }
}

/// Everything the transcript shows: the bounded audit tail and the facts the page and its polls need.
#[derive(Debug)]
pub(crate) struct ActivityFacts {
    /// The audit's newest lines, oldest first. `None` is "the audit could not be read"; `Some(vec![])`
    /// is "the audit has no lines", which the page says differently.
    pub(crate) audit: Option<Vec<Value>>,
    /// True when the audit held more lines than the bound, so the page says older calls are missing.
    pub(crate) truncated: bool,
    /// The instant a running call's duration is measured to. A request reads it once.
    pub(crate) now_ms: u64,
    /// This boot's id, carried in every cursor so a cursor from a previous process cannot name a
    /// row in this one's numbering.
    pub(crate) boot: u64,
    /// This boot's panel token; the loopback page carries it in its meta tag and Owner-abort forms.
    #[cfg(test)]
    pub(crate) panel_token: String,
    /// Every working registry record plus the transactions the audit names: this process's retained
    /// records and, with `retained: false`, groups whose receipts are gone. Both pages share the list.
    #[cfg(test)]
    pub(crate) txns: Vec<panel::TxnFact>,
    /// The live terminal sessions, with their holders and goals, for the rail.
    #[cfg(test)]
    pub(crate) sessions: Vec<panel::SessionFacts>,
    /// The transaction `?txn=<id>` names, when the query carried one.
    #[cfg(test)]
    pub(crate) selected_txn: Option<String>,
    /// The session `?session=<id>` names, before [`selected_session`] checks it against the record.
    #[cfg(test)]
    pub(crate) selected_session: Option<String>,
    /// This machine's own name, read from the device's environment (`COMPUTERNAME`, `HOSTNAME`), or
    /// `this machine` when the process cannot read one. It is never guessed from a client's report.
    #[cfg(test)]
    pub(crate) host: String,
    /// The running release's version: the launcher's signed facts, never `CARGO_PKG_VERSION`.
    #[cfg(test)]
    pub(crate) version: String,
    /// The release channel the booted sidecar named.
    #[cfg(test)]
    pub(crate) channel: String,
}

#[cfg(test)]
mod tests;

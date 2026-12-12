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
mod rows;

#[cfg(test)]
pub(crate) use page::cursor_string;
pub(crate) use page::{page_of, parse_cursor, DEFAULT_LIMIT, MAX_ROWS};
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

/// The transcript's stylesheet, rendered through [`summrise_ui::style`] after the shared tokens.
#[cfg(test)]
pub(crate) const STYLES: &str = r##"
  body.activity-page { font-size:var(--fs-md); line-height:var(--lh-body); font-variant-numeric:tabular-nums; }
  :where(body.activity-page) a { color:var(--accent); }
  :where(body.activity-page) a:hover { color:var(--accent-hover); }

  .activity-brand { display:flex; align-items:baseline; flex-wrap:wrap; gap:var(--sp-2); }
  .activity-brand .brand-name { font-family:var(--font); font-size:17px; font-weight:650; }
  .stem, .activity-release { color:var(--muted); font-size:12px; }
  .activity-release { display:flex; align-items:center; flex-wrap:wrap; gap:var(--sp-2); }
  #activity-state { font-size:13px; }
  #activity-error { font-size:13px; color:var(--error); }
  .activity-reload { min-height:var(--control-h); padding:var(--sp-1) var(--sp-3); border:1px solid var(--line); border-radius:var(--radius-xs); background:var(--surface); color:var(--ink); font:inherit; font-size:13px; cursor:pointer; }
  .activity-reload:hover { border-color:var(--accent); }
  .activity-head .spacer { flex:1; }
  .activity-pill, .release-state { display:inline-flex; align-items:center; gap:var(--sp-2); }
  .activity-pill { min-width:0; font-size:13px; }
  .dot, .session-dot { display:inline-block; flex:none; width:7px; height:7px; border-radius:50%; background:var(--muted); }
  .dot, .session-dot.live { background:var(--accent); }
  .host-name, .mono { font-family:var(--font-mono); overflow-wrap:anywhere; }
  .terminal-link { min-height:32px; display:inline-flex; align-items:center; font-size:13px; }
  a:focus-visible, button:focus-visible, select:focus-visible, summary:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  @media (forced-colors: active) { a:focus-visible, button:focus-visible, select:focus-visible, summary:focus-visible { outline: 2px solid CanvasText; } }

  .document { display:grid; gap:var(--sp-5); min-width:0; }
  .document > *, .session-work > *, .ledger-entry > * { min-width:0; }
  .ledger-rail { font-size:13px; }
  .rail-label { margin:0 0 var(--sp-3); color:var(--ink); font-size:var(--fs-lg); line-height:var(--lh-section); font-weight:600; }
  .session-selector { display:grid; gap:var(--sp-2); }
  .rail-session { display:flex; flex:0 1 auto; align-items:baseline; flex-wrap:wrap; gap:var(--sp-2); min-width:0; max-width:100%; padding:var(--sp-2) var(--sp-3); border:1px solid var(--line); border-radius:var(--radius-xs); background:var(--surface); }
  .rail-session:has([aria-current="page"]) { border-color:var(--accent); background:var(--accent-soft); }
  .rail-session-name { min-width:0; font-weight:600; overflow-wrap:anywhere; }
  .rail-session-name a { display:inline-block; min-height:32px; padding:4px 0; overflow-wrap:anywhere; }
  .rail-session-name a[aria-current="page"] { color:var(--accent-on-soft); }
  .rail-holder { max-width:100%; color:var(--muted); font-size:12px; overflow-wrap:anywhere; }
  .rail-session:has([aria-current="page"]) .rail-holder { color:var(--sidebar-muted); }
  .record-guide { margin-top:var(--sp-2); color:var(--muted); }
  .record-guide summary { font-size:13px; }
  .rail-note, .rail-none, .rail-record, .rail-legend { margin:var(--sp-2) 0; font-size:13px; color:var(--muted); }
  .session-work { min-width:0; }
  .goal { padding:0 0 var(--sp-5); border-bottom:1px solid var(--line); }
  .goal-label { margin:0 0 var(--sp-2); color:var(--muted); font-size:12px; font-weight:600; letter-spacing:.05em; }
  /* THE ACTIVITY PAGE'S h1 IS ALWAYS THE PAGE TITLE. Every variant is scoped under `.goal`, because
     a selector list does not pool specificity: a bare `.goal-missing` member is still (0,1,0) and
     loses `font-size` to the shared `.local-workspace h1` (0,1,1) in device/ui — the page would only
     look right while that shared rule happened to declare the same scale. Each scoped selector is
     (0,2,0), so the activity surface states the scale itself; only the missing-session state adds the
     alarm colour. */
  .goal .goal-title, .goal .goal-none, .goal .goal-missing { margin:0 0 var(--sp-3); font-family:var(--font); font-size:var(--fs-xl); font-weight:var(--fw-display); line-height:var(--lh-page); letter-spacing:-.025em; overflow-wrap:anywhere; }
  .goal .goal-missing { color:var(--error); }
  .goal-meta { margin:0; color:var(--muted); font-size:13px; overflow-wrap:anywhere; }
  .goal-totals { margin:var(--sp-3) 0 0; font-size:13px; font-weight:500; }
  .goal-totals-label { color:var(--muted); font-weight:var(--fw-regular); }
  .goal-source { margin:var(--sp-2) 0 0; color:var(--muted); font-size:12px; }
  .ledger { margin-top:var(--sp-5); padding:var(--sp-5); border:1px solid var(--line); border-radius:var(--radius); background:var(--surface); }
  .ledger-group-head { margin:0 0 var(--sp-3); font-size:13px; color:var(--muted); font-weight:600; }
  /* A group heading and its note are separate lines; the h2's own bottom margin is pulled in so
     the pair reads as one block above the entries. */
  .ledger-group-note { margin:calc(-1 * var(--sp-2)) 0 var(--sp-3); font-weight:var(--fw-regular); overflow-wrap:anywhere; }
  .ledger-entry { padding:var(--sp-4) 0; border-bottom:1px solid var(--line); }
  .ledger-entry:last-child { border-bottom:0; }
  .ledger-entry[data-expanded="true"] { padding-top:0; }
  .ledger-line { display:flex; align-items:baseline; flex-wrap:wrap; gap:var(--sp-2); min-width:0; }
  .ledger-time { color:var(--muted); font-family:var(--font-mono); font-size:12px; }
  .ledger-purpose { margin:0; flex:1 1 16rem; min-width:0; font-family:var(--font); font-size:var(--fs-purpose); font-weight:600; line-height:1.45; overflow-wrap:anywhere; }
  span.ledger-purpose { font-size:13px; }
  .ledger-meta { flex:1 1 100%; color:var(--muted); font-size:12px; overflow-wrap:anywhere; }
  .ledger-receipt-link { display:inline-block; min-height:32px; padding:4px 0; font-size:13px; }
  .chip { display:inline-flex; align-items:center; padding:2px var(--sp-2); border:1px solid var(--line); border-radius:var(--radius-xs); font-size:13px; overflow-wrap:anywhere; }
  .chip.status-failed, .chip.decision-deny, .state-aborted { color:var(--error); background:var(--error-soft); }
  .chip.status-ok, .state-committed { color:var(--accent-on-soft); background:var(--accent-soft); }
  .chip.status-running, .state-working { color:var(--muted); background:var(--panel-2); }
  .ledger-spark { display:inline-flex; gap:3px; }
  .ledger-spark i { display:block; width:5px; height:5px; border-radius:50%; background:var(--accent); }
  .ledger-spark .bad { background:var(--error); }
  .ledger-spark .work { background:var(--muted); }
  .current-refusal { margin:var(--sp-3) 0; padding:var(--sp-3); border-left:2px solid var(--error); background:var(--error-soft); color:var(--error); font-size:13px; }
  .work-observation { margin-top:var(--sp-3); }
  .effects, .observed { margin:var(--sp-2) 0; color:var(--muted); font-size:13px; }
  .effects-label { display:block; color:var(--ink); font-weight:600; margin-bottom:var(--sp-1); }
  .work-evidence { margin-top:var(--sp-3); }
  .work-evidence > summary { color:var(--accent); font-size:13px; }
  .ledger-spread { display:grid; grid-template-columns:minmax(0,1fr); gap:var(--sp-5); margin-top:var(--sp-4); }
  .said, .did, .left { min-width:0; }
  .ledger-col-label { margin:0 0 var(--sp-2); font-size:13px; font-weight:600; }
  .claim-text, .claim-by, .claim-note { margin:var(--sp-2) 0; font-size:var(--fs-md); overflow-wrap:anywhere; }
  .claim-by, .claim-note { color:var(--muted); }
  .ledger-steps { display:grid; gap:var(--sp-2); }
  .step { min-width:0; padding:var(--sp-3); background:var(--panel-2); border:1px solid var(--line); border-radius:var(--radius-xs); }
  .step[data-status="failed"] { border-left:2px solid var(--error); }
  .step[data-kind="unknown"] { border-style:dashed; }
  .step-tool, .step-args { font-family:var(--font-mono); font-size:13px; overflow-wrap:anywhere; }
  .step-args, .step-outcome { margin-top:var(--sp-1); color:var(--muted); font-size:13px; }
  .receipt { border-left:2px solid var(--line-strong); padding-left:var(--sp-3); font-size:13px; }
  .receipt-big { font-family:var(--font); font-size:13px; font-weight:600; }
  .receipt-declared, .receipt-observed, .receipt-drift { display:flex; flex-wrap:wrap; align-items:baseline; gap:var(--sp-2); margin:0 0 var(--sp-2); }
  .receipt-label, .receipt-drift-label { font-size:13px; color:var(--muted); }
  .receipt-summary, .receipt-dim, .receipt-pending, .receipt-clear, .receipt-reason { margin:var(--sp-2) 0; font-size:13px; overflow-wrap:anywhere; }
  .receipt-dim, .receipt-clear { color:var(--muted); }
  .receipt-pending, .receipt-alert, .receipt-drift { color:var(--error); font-size:13px; }
  /* The Owner recovery form: a deliberate destructive control, not body text with a button. */
  .txn-abort { display:grid; gap:var(--sp-2); margin:var(--sp-4) 0 0; padding:var(--sp-3); border:1px solid var(--line); border-left:2px solid var(--danger); border-radius:var(--radius-xs); background:var(--panel-2); }
  .txn-abort .hint { margin:0; color:var(--muted); font-size:13px; }
  .txn-abort button { justify-self:start; min-height:var(--control-h); padding:var(--sp-2) var(--sp-3); border:1px solid var(--danger); border-radius:var(--radius-xs); background:var(--surface); color:var(--danger); font:inherit; font-size:13px; font-weight:600; cursor:pointer; }
  .txn-abort button:hover { background:var(--danger-soft); }
  .work-history, .older-activity, .transcript { padding:var(--sp-4) var(--sp-5); border:1px solid var(--line); border-radius:var(--radius); background:var(--surface); }
  .work-history > summary, .older-activity > summary, .transcript > summary { color:var(--ink); font-size:13px; font-weight:600; }
  .work-history { margin-top:var(--sp-5); padding:var(--sp-3) 0 0; background:transparent; border-width:1px 0 0; border-radius:0; }
  .older-why, .ledger-note, .ledger-none, .ledger-empty, .ledger-missing { color:var(--muted); font-size:13px; }
  .ledger-missing { padding:var(--sp-4) var(--sp-5); margin:0; }
  .ledger-empty b { display:block; }
  .ledger-unknown-row { display:flex; flex-wrap:wrap; gap:var(--sp-2); padding:var(--sp-3) 0; border-bottom:1px solid var(--line); }
  .ledger-tool, .ledger-args { font-family:var(--font-mono); font-size:13px; overflow-wrap:anywhere; }
  .ledger-outcome { color:var(--muted); font-size:13px; }
  .activity-machine { margin:var(--sp-2) 0 var(--sp-4); color:var(--muted); font-size:12px; }
  .activity-toolbar { display:flex; flex-wrap:wrap; align-items:center; gap:var(--sp-3); margin:var(--sp-3) 0; }
  .activity-count { font-size:12px; color:var(--muted); }
  .activity-filter { min-height:32px; background:var(--surface); border:1px solid var(--line-strong); padding:0 var(--sp-2); }
  .activity-turn { margin:var(--sp-4) 0; }
  .activity-turn-label { margin:0 0 var(--sp-2); font-size:12px; color:var(--muted); }
  .activity-row { padding:var(--sp-3) 0; border-top:1px solid var(--line); min-width:0; }
  .activity-line { display:flex; flex-wrap:wrap; align-items:baseline; gap:var(--sp-2); min-width:0; }
  .activity-tool, .activity-args { font-family:var(--font-mono); font-size:13px; overflow-wrap:anywhere; }
  .activity-args { flex:1 1 100%; color:var(--muted); }
  .activity-verb, .activity-duration, .activity-time { font-size:12px; color:var(--muted); }
  .activity-glyph.status-failed { color:var(--error); }
  .activity-detail { margin-top:var(--sp-2); }
  .activity-kv { display:grid; grid-template-columns:6rem minmax(0,1fr); gap:var(--sp-1) var(--sp-3); margin:var(--sp-2) 0; font-size:13px; }
  .activity-kv dt { color:var(--muted); }
  .activity-kv dd { margin:0; font-family:var(--font-mono); overflow-wrap:anywhere; }
  .activity-run summary { color:var(--accent); font-size:13px; }
  .activity-preview { padding:var(--sp-3); background:var(--panel-2); border:1px solid var(--line); border-radius:var(--radius-xs); white-space:pre-wrap; overflow-wrap:anywhere; font-size:13px; }
  .activity-preview-label { font-size:12px; color:var(--muted); }
  .activity-none, .activity-hint { margin:var(--sp-4) 0; color:var(--muted); font-size:13px; }
  .activity-none b { display:block; color:var(--ink); }
  .activity-foot { display:flex; flex-wrap:wrap; gap:var(--sp-3); padding:var(--sp-4) var(--device-gutter); border-top:1px solid var(--line); color:var(--muted); font-size:12px; }
  .activity-foot .spacer { flex:1; }
  kbd { padding:1px 4px; border:1px solid var(--line-strong); border-radius:3px; font-size:12px; }
  @media (max-width:900px) { .ledger-spread { grid-template-columns:1fr; } }
  @media (max-width:600px) {
    .activity-head { gap:var(--sp-2); }
    .activity-head .device-nav { flex-basis:100%; }
    .activity-head .spacer { display:none; }
    .activity-release { flex-basis:100%; }
    .activity-main { padding-top:var(--sp-4); }
    .ledger, .older-activity, .transcript, .ledger-missing { padding:var(--sp-4); }
    .rail-session { flex-basis:100%; }
    /* One status row above the purpose, then the purpose, then the counts: the chip is never
       orphaned between the title and the metadata. */
    .ledger-line { display:grid; grid-template-columns:auto auto 1fr; align-items:center; column-gap:var(--sp-2); row-gap:var(--sp-1); }
    .ledger-time { grid-area:1 / 1; }
    .ledger-line > .chip { grid-area:1 / 2; justify-self:start; }
    .ledger-spark { grid-area:1 / 3; justify-self:start; }
    .ledger-purpose { grid-area:2 / 1 / auto / -1; }
    .ledger-meta { grid-area:3 / 1 / auto / -1; }
    .activity-kv { grid-template-columns:4.5rem minmax(0,1fr); }
  }
"##;

/// The page's only script: poll, append/update, filter, follow and run expand.
#[cfg(test)]
pub(crate) const VIEW_SCRIPT: &str = r##"(function () {
  "use strict";
  var feed = document.getElementById("feed");
  if (!feed) return;
  var stateLine = document.getElementById("activity-state");
  var filter = document.getElementById("activity-filter");
  var meta = document.querySelector('meta[name="summrise-panel"]');
  var token = meta ? meta.getAttribute("content") : "";
  var boot = feed.getAttribute("data-boot") || "";
  var cursor = feed.getAttribute("data-next") || "";
  var follow = true;
  var polling = false;
  var failures = 0;
  var reloading = false;
  // A persistent refusal (a rotated panel token answers 403 forever) used to reload the page,
  // which answered 403 again: an endless reload loop. Once stopped, the page says why and waits
  // for the explicit Reload button instead.
  var stopped = false;
  var seen = new Map();
  var active = true;
  var viewUrl = window.location.href.split("#")[0];
  var pollTimer;
  var durationTimer;
  function currentView() {
    return active && !reloading && !stopped && feed.isConnected && window.location.href.split("#")[0] === viewUrl;
  }
  window.addEventListener("pagehide", function () {
    active = false;
    window.clearInterval(pollTimer);
    window.clearInterval(durationTimer);
  });
  window.addEventListener("pageshow", function (event) {
    if (event.persisted) reloadPage();
  });

  function el(tag, cls, text) {
    var node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text !== undefined && text !== null) node.textContent = String(text);
    return node;
  }

  function fmtDur(ms) {
    return ms < 1000 ? Math.round(ms) + "ms" : (ms / 1000).toFixed(1) + "s";
  }

  function addKv(parent, key, value, cls) {
    parent.append(el("dt", "", key));
    parent.append(el("dd", cls || "", value));
  }

  function reloadPage() {
    if (reloading) return;
    reloading = true;
    window.location.reload();
  }

  // Stop polling for good, keep the page readable, and state the reason next to a manual Reload.
  function stopWithError(reason) {
    if (stopped) return;
    stopped = true;
    window.clearInterval(pollTimer);
    if (stateLine) stateLine.textContent = "offline";
    var note = document.getElementById("activity-error");
    if (note) {
      note.textContent = reason;
      note.hidden = false;
    }
    var button = document.getElementById("activity-reload");
    if (button) button.hidden = false;
  }

  // The only way back once the loop has stopped: one reload per explicit click, never a loop.
  var reloadButton = document.getElementById("activity-reload");
  if (reloadButton) {
    reloadButton.addEventListener("click", function () {
      window.location.reload();
    });
  }

  function applyCounts(counts) {
    if (!counts) return;
    var box = document.querySelector(".activity-counts");
    if (box) {
      box.setAttribute("data-total", counts.total);
      box.setAttribute("data-failed", counts.failed);
    }
    var total = document.querySelector("[data-count-total]");
    if (total) {
      total.textContent = String(counts.total);
      total.setAttribute("data-count-total", counts.total);
    }
    var failed = document.querySelector("[data-count-failed]");
    if (failed) {
      failed.textContent = String(counts.failed);
      failed.setAttribute("data-count-failed", counts.failed);
    }
    var groups = counts.groups || {};
    var spans = document.querySelectorAll(".activity-count[data-group]");
    for (var i = 0; i < spans.length; i += 1) {
      var key = spans[i].getAttribute("data-group");
      var value = groups[key];
      if (typeof value !== "number") continue;
      spans[i].setAttribute("data-count", value);
      var number = spans[i].querySelector("b");
      if (number) number.textContent = String(value);
    }
  }

  function rowMeta(node) {
    var end = node.getAttribute("data-end-seq");
    return {
      status: node.getAttribute("data-status") || "",
      end_seq: end && end !== "null" ? Number(end) : null
    };
  }

  function seedSeen() {
    var nodes = feed.querySelectorAll(".activity-row[data-id]");
    for (var i = 0; i < nodes.length; i += 1) {
      var id = Number(nodes[i].getAttribute("data-id"));
      if (!isNaN(id)) seen.set(id, rowMeta(nodes[i]));
    }
  }

  function refreshRunningDurations() {
    var now = Date.now();
    var rows = feed.querySelectorAll('[data-status="running"][data-started]');
    for (var i = 0; i < rows.length; i += 1) {
      var started = Number(rows[i].getAttribute("data-started"));
      if (!isFinite(started)) continue;
      var text = fmtDur(Math.max(0, now - started));
      var duration = rows[i].querySelector(".activity-duration");
      if (duration) duration.textContent = text;
      var detail = rows[i].querySelector(".activity-detail-duration");
      if (detail) detail.textContent = text;
    }
  }

  function applyFilter() {
    var value = filter ? filter.value : "all";
    var rows = feed.querySelectorAll(".activity-row[data-group]");
    for (var i = 0; i < rows.length; i += 1) {
      rows[i].hidden = value !== "all" && rows[i].getAttribute("data-group") !== value;
    }
  }
  if (filter) filter.addEventListener("change", applyFilter);
  applyFilter();

  function lastTurn() {
    var turns = feed.querySelectorAll(".activity-turn");
    return turns.length ? turns[turns.length - 1] : null;
  }

  function loadRunBlock(details) {
    if (!details.open || details.getAttribute("data-loaded")) return;
    var id = details.getAttribute("data-run");
    var body = details.querySelector(".activity-run-body");
    if (!id || !body) return;
    details.setAttribute("data-loaded", "1");
    loadRun(body, id);
  }

  function watchRun(details) {
    details.addEventListener("toggle", function () { loadRunBlock(details); });
  }

  function runBlock(id) {
    var details = el("details", "activity-run");
    details.setAttribute("data-run", id);
    details.append(el("summary", "", "Run " + id));
    details.append(el("div", "activity-run-body"));
    watchRun(details);
    return details;
  }

  function watchRuns() {
    var blocks = feed.querySelectorAll("details[data-run]");
    for (var i = 0; i < blocks.length; i += 1) watchRun(blocks[i]);
  }

  function rowNode(row) {
    var node = el("article", "activity-row status-" + row.status);
    node.setAttribute("data-id", String(row.id));
    node.setAttribute("data-seq", String(row.seq));
    node.setAttribute("data-group", row.group);
    node.setAttribute("data-status", row.status);
    node.setAttribute("data-started", String(row.at_ms));
    node.setAttribute(
      "data-end-seq",
      row.end_seq === null || row.end_seq === undefined ? "null" : String(row.end_seq)
    );

    var line = el("div", "activity-line");
    var glyph = row.running ? "\u2026" : (row.failed ? "\u2717" : "\u2713");
    line.append(el("span", "activity-glyph status-" + row.status, glyph));
    line.append(el("span", "activity-tool", row.tool));
    if (row.verb) line.append(el("span", "activity-verb", row.verb));
    if (row.decision) line.append(el("span", "chip decision-" + row.decision, row.decision));
    line.append(el("span", "chip status-" + row.status, row.status));
    if (row.args) line.append(el("span", "activity-args", row.args));
    if (row.outcome) line.append(el("span", "chip outcome", row.outcome));
    line.append(el("span", "activity-duration", fmtDur(row.duration_ms)));
    var time = el("time", "activity-time", row.time);
    time.setAttribute("datetime", row.started);
    time.setAttribute("title", row.started);
    line.append(time);
    node.append(line);

    var detail = el("div", "activity-detail");
    var kv = el("dl", "activity-kv");
    addKv(kv, "call", "#" + row.id);
    addKv(kv, "decision", row.decision || "\u2014");
    addKv(kv, "duration", fmtDur(row.duration_ms), "activity-detail-duration");
    addKv(kv, "outcome", row.running ? "running" : (row.status + (row.outcome ? " \u00b7 " + row.outcome : "")));
    if (row.caller) addKv(kv, "via", row.caller);
    if (row.error) addKv(kv, "error", row.error);
    if (row.session) addKv(kv, "session", row.session);
    detail.append(kv);
    if (row.run_id) detail.append(runBlock(row.run_id));
    node.append(detail);

    return node;
  }

  function setRowsState() {
    if (feed.getAttribute("data-state") === "rows") return;
    var none = feed.querySelector(".activity-none");
    if (none) none.remove();
    feed.setAttribute("data-state", "rows");
  }

  function insertRow(row) {
    var id = Number(row.id);
    var incoming = {
      status: row.status,
      end_seq: row.end_seq === null || row.end_seq === undefined ? null : Number(row.end_seq)
    };
    var existing = feed.querySelector('.activity-row[data-id="' + row.id + '"]');
    var meta = seen.get(id) || (existing ? rowMeta(existing) : null);
    // The route keeps re-sending a completed row until the cursor passes it. The page already
    // has that fact: replacing the node would close an open run detail every second.
    if (existing && meta && meta.status === incoming.status && meta.end_seq === incoming.end_seq) {
      return;
    }
    var node = rowNode(row);
    seen.set(id, incoming);
    if (existing) {
      var reopen = null;
      var open = existing.querySelectorAll("details[data-run]");
      for (var i = 0; i < open.length; i += 1) {
        if (open[i].open) { reopen = open[i].getAttribute("data-run"); break; }
      }
      existing.replaceWith(node);
      if (reopen !== null) {
        var replacements = node.querySelectorAll("details[data-run]");
        for (var j = 0; j < replacements.length; j += 1) {
          if (replacements[j].getAttribute("data-run") === reopen) {
            replacements[j].open = true;
            loadRunBlock(replacements[j]);
            break;
          }
        }
      }
      applyFilter();
      return;
    }
    setRowsState();
    if (row.turn || !lastTurn()) {
      var section = el("section", "activity-turn");
      section.append(el("p", "activity-turn-label", row.turn_label));
      section.append(node);
      feed.append(section);
    } else {
      lastTurn().append(node);
    }
    applyFilter();
  }

  async function loadRun(body, id) {
    if (!currentView() || !body.isConnected) return;
    try {
      var response = await fetch("/api/runs/" + encodeURIComponent(id), {
        headers: { "x-summrise-panel": token },
        cache: "no-store"
      });
      if (!currentView() || !body.isConnected) return;
      if (response.status === 401 || response.status === 403) {
        stopWithError("Run details stopped: the panel token was refused (HTTP " + response.status + "). Reload to sign in again.");
        return;
      }
      if (!response.ok) throw new Error("status " + response.status);
      var answer = await response.json();
      if (!currentView() || !body.isConnected) return;
      var run = answer.run || {};
      var argv = Array.isArray(run.args) && run.args.length ? " " + run.args.join(" ") : "";
      var code = run.exit_code === null || run.exit_code === undefined
        ? (run.timed_out ? "timed out" : "no exit code")
        : "exit " + run.exit_code;
      body.textContent = "";
      var kv = el("dl", "activity-kv");
      addKv(kv, "command", (run.command || "") + argv);
      addKv(kv, "cwd", run.cwd || "\u2014");
      addKv(kv, "result", code + " \u00b7 " + fmtDur(run.duration_ms || 0));
      addKv(kv, "output", "stdout " + (run.stdout_bytes == null ? "?" : run.stdout_bytes) + " B \u00b7 stderr " + (run.stderr_bytes == null ? "?" : run.stderr_bytes) + " B");
      body.append(kv);
      if (run.stdout_preview) {
        body.append(el("p", "activity-preview-label", "stdout"));
        body.append(el("pre", "activity-preview", run.stdout_preview));
      }
      if (run.stderr_preview) {
        body.append(el("p", "activity-preview-label", "stderr"));
        body.append(el("pre", "activity-preview", run.stderr_preview));
      }
    } catch (error) {
      if (!currentView() || !body.isConnected) return;
      body.textContent = "run " + id + " unavailable (" + error.message + ")";
    }
  }

  // The call list is a disclosure at the document's end. Following its tail only makes sense while
  // that disclosure is open: a closed list must never drag the reader away from the goal.
  function following() {
    var details = feed.closest ? feed.closest("details") : null;
    return follow && (!details || details.open);
  }

  async function tick() {
    if (!currentView() || polling || !cursor || feed.getAttribute("data-state") === "unreadable") return;
    polling = true;
    try {
      var response = await fetch("/api/activity?after=" + encodeURIComponent(cursor) + "&limit=200", {
        headers: { "x-summrise-panel": token },
        cache: "no-store"
      });
      if (!currentView()) return;
      if (response.status === 401 || response.status === 403) {
        stopWithError("Activity updates stopped: the panel token was refused (HTTP " + response.status + "). Reload to sign in again.");
        return;
      }
      if (!response.ok) throw new Error("status " + response.status);
      var answer = await response.json();
      if (!currentView()) return;
      failures = 0;
      applyCounts(answer.counts);
      var rows = Array.isArray(answer.rows) ? answer.rows : [];
      for (var i = 0; i < rows.length; i += 1) insertRow(rows[i]);
      if (typeof answer.next === "number") cursor = boot + "." + answer.next;
      if (stateLine) stateLine.textContent = "live";
      if (answer.more) {
        polling = false;
        await tick();
        return;
      }
      if (following()) window.scrollTo(0, document.body.scrollHeight);
    } catch (error) {
      if (!currentView()) return;
      failures += 1;
      var reason = error && error.message ? error.message : "the machine did not answer";
      if (failures >= 3) {
        stopWithError("Activity updates stopped after 3 failed polls: " + reason + ". Reload to try again.");
        return;
      }
      if (stateLine) stateLine.textContent = "stale · retrying (" + failures + "/3)";
    } finally {
      polling = false;
    }
  }

  document.addEventListener("keydown", function (event) {
    if (event.key !== "f" || event.metaKey || event.ctrlKey || event.altKey) return;
    var tag = event.target && event.target.tagName;
    if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
    follow = !follow;
  });

  seedSeen();
  watchRuns();
  if (feed.getAttribute("data-state") !== "unreadable") {
    void tick();
    pollTimer = window.setInterval(function () { void tick(); }, 1000);
  }
  durationTimer = window.setInterval(function () {
    if (currentView()) refreshRunningDurations();
  }, 1000);
})();"##;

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

/// The rows of one turn, oldest first.
#[cfg(test)]
struct Turn<'a> {
    label: &'a str,
    started: &'a str,
    rows: Vec<&'a ActivityRow>,
}

#[cfg(test)]
fn turns(rows: &[ActivityRow]) -> Vec<Turn<'_>> {
    let mut turns: Vec<Turn<'_>> = Vec::new();
    for row in rows {
        if row.turn || turns.is_empty() {
            turns.push(Turn {
                label: &row.turn_label,
                started: &row.started,
                rows: Vec::new(),
            });
        }
        if let Some(turn) = turns.last_mut() {
            turn.rows.push(row);
        }
    }

    turns
}

/// One observed call inside a ledger entry. It is the row the page draws, never a summary.
#[derive(Clone, Debug)]
#[cfg(test)]
struct LedgerStep {
    tool: String,
    args: String,
    outcome: String,
    status: String,
    duration_ms: u64,
    at_ms: u64,
    time: String,
    /// A policy refusal, or a legacy non-process capability refusal. An ambiguous historical
    /// `runs.exec` refusal does not establish a policy refusal or whether a process ran.
    refused: bool,
    process: ProcessExecution,
    unknown: bool,
}

#[derive(Clone, Copy, Debug)]
#[cfg(test)]
enum ProcessExecution {
    Ran,
    NotRun,
    Unknown,
}

#[cfg(test)]
impl LedgerStep {
    fn spark_class(&self) -> &'static str {
        match self.status.as_str() {
            "failed" => "bad",
            "running" => "work",
            _ => "ok",
        }
    }
}

/// One transaction, as the record can answer it: the claim (purpose and author), the calls the
/// bounded window observed, and the receipt the device still holds.
#[derive(Clone, Debug)]
#[cfg(test)]
struct LedgerGroup {
    id: String,
    purpose: String,
    author: String,
    session: Option<String>,
    state: String,
    reason: Option<String>,
    retained: bool,
    started_at_ms: u64,
    duration_ms: u64,
    calls: u64,
    failures: u64,
    refusals: u64,
    steps: Vec<LedgerStep>,
    window_calls: usize,
    window_failures: usize,
    window_refusals: usize,
}

#[cfg(test)]
impl LedgerGroup {
    fn purpose_or_unknown(&self) -> &str {
        if self.purpose.is_empty() {
            "(purpose not retained)"
        } else {
            &self.purpose
        }
    }

    fn start_time(&self) -> String {
        panel::local_at(self.started_at_ms)
            .map(|at| at.format("%H:%M").to_string())
            .unwrap_or_default()
    }

    fn started_utc(&self) -> String {
        crate::store::format_utc(self.started_at_ms / 1_000)
    }

    fn duration_text(&self) -> String {
        duration_text(self.duration_ms)
    }

    fn is_working(&self) -> bool {
        self.state == "working"
    }

    /// The receipt as the drift rule may read it: the declared ending and the device's own counts.
    ///
    /// A receipt this process does not hold declared no ending, so `retained` travels with the
    /// reading and the rule returns no sentence for it.
    fn reading(&self) -> ReceiptReading<'_> {
        ReceiptReading {
            state: &self.state,
            calls: self.calls,
            failures: self.failures,
            refusals: self.refusals,
            retained: self.retained,
        }
    }
}

/// What the drift sentence may read: the declared ending and the device's own counts.
///
/// The receipt also carries a purpose, a reason and the goals at its two ends. Those are text its
/// author wrote, and the sentence is arithmetic over what the device observed, so they are not on
/// this type: there is nothing here for a later edit to read. `reason` is drawn beside the receipt
/// in its own words and is never reworded into the hint.
#[derive(Clone, Copy, Debug)]
#[cfg(test)]
pub(crate) struct ReceiptReading<'a> {
    pub(crate) state: &'a str,
    pub(crate) calls: u64,
    pub(crate) failures: u64,
    pub(crate) refusals: u64,
    /// Whether this process still holds the receipt. An orphan declared no ending to compare.
    pub(crate) retained: bool,
}

/// The one drift rule: the declared ending against the calls the device observed.
///
/// `None` is the normal case — a clean commit, a working transaction, an abort over a failure or a
/// refusal, and a receipt this process no longer holds. The sentence names the ending and counts
/// only the side that disagrees; it never repeats the receipt's total and never says what the
/// author meant.
#[cfg(test)]
pub(crate) fn drift(group: &ReceiptReading<'_>) -> Option<String> {
    if !group.retained {
        return None;
    }
    match group.state {
        "committed" if group.failures > 0 => Some(format!(
            "Committed over {}.",
            call_noun(group.failures, "failed")
        )),
        "committed" if group.refusals > 0 => Some(format!(
            "Committed over {}.",
            call_noun(group.refusals, "refused")
        )),
        "aborted" if group.failures == 0 && group.refusals == 0 && group.calls > 0 => {
            Some(format!(
                "Aborted after {} — the ending is the author's, not the record's.",
                call_noun(group.calls, "clean")
            ))
        }
        "committed" | "aborted" if group.calls == 0 => {
            Some("Ended with no calls recorded.".to_owned())
        }
        _ => None,
    }
}

/// `1 failed call`, `2 failed calls`: the drift sentence's adjective travels with the noun.
#[cfg(test)]
fn call_noun(count: u64, adjective: &str) -> String {
    count_noun(count, &format!("{adjective} call"))
}

/// The ledger's answer from one read: the transaction groups and the rows that rode no
/// transaction. An unclassifiable row stays visible in the section that draws it, counted there.
#[cfg(test)]
struct Ledger {
    groups: Vec<LedgerGroup>,
    loose: Vec<LedgerStep>,
}

/// Build the ledger from the registry's transactions and the audit's rows.
///
/// **The receipt is the registry's record, and the row's `txn` field is the only grouping.** A
/// transaction the registry still holds carries its counts and its declared ending; one it does not
/// (a restart, or eviction past the retention window) is still drawn from the audit, but the page
/// says its receipt is not retained and invents neither counts nor an outcome. Its claim is the one
/// `http::txn_facts` joined from the transaction's own `txn.begin` row in this tail, so a purpose is
/// shown only when the record still holds it — an absent one says so. A call whose row carries no
/// txn is not guessed into a transaction: it is drawn under "Rows with no transaction".
#[cfg(test)]
fn ledger(facts: &ActivityFacts) -> Ledger {
    use std::collections::BTreeMap;

    let audit = facts.audit.as_deref().unwrap_or(&[]);
    let mut groups: BTreeMap<String, LedgerGroup> = BTreeMap::new();
    for fact in &facts.txns {
        groups.insert(
            fact.id.clone(),
            LedgerGroup {
                id: fact.id.clone(),
                purpose: fact.purpose.clone(),
                author: fact.author.clone(),
                session: fact.session.clone(),
                state: fact.state.clone(),
                reason: fact.reason.clone(),
                retained: fact.retained,
                started_at_ms: fact.started_at_ms,
                duration_ms: fact.duration_ms,
                calls: fact.calls,
                failures: fact.failures,
                refusals: fact.refusals,
                steps: Vec::new(),
                window_calls: 0,
                window_failures: 0,
                window_refusals: 0,
            },
        );
    }

    let mut loose = Vec::new();
    for (begin, end) in panel::call_pairs(audit) {
        let tool = begin
            .get("tool")
            .and_then(Value::as_str)
            .filter(|tool| !tool.is_empty())
            .unwrap_or("unknown");
        let row_txn = begin
            .get("txn")
            .or_else(|| end.and_then(|end| end.get("txn")))
            .and_then(Value::as_str)
            .filter(|txn| !txn.is_empty());
        let step = ledger_step(tool, begin, end, facts.now_ms);
        // The declaration itself is not a step of the work; its call rows still carry the txn.
        if tool.starts_with("txn.") {
            continue;
        }
        match row_txn.and_then(|id| groups.get_mut(id)) {
            Some(group) => {
                if step.status == "failed" {
                    group.window_failures += 1;
                    if step.refused {
                        group.window_refusals += 1;
                    }
                }
                group.window_calls += 1;
                group.steps.push(step);
            }
            None => loose.push(step),
        }
    }

    let mut groups: Vec<LedgerGroup> = groups.into_values().collect();
    groups.sort_by(|left, right| {
        right
            .started_at_ms
            .cmp(&left.started_at_ms)
            .then_with(|| right.id.cmp(&left.id))
    });

    Ledger { groups, loose }
}

/// One call pair as a ledger step, with the audit's own outcome and duration.
#[cfg(test)]
fn ledger_step(tool: &str, begin: &Value, end: Option<&Value>, now_ms: u64) -> LedgerStep {
    let at_ms = begin.get("ts_ms").and_then(Value::as_u64).unwrap_or(0);
    // Policy denies and unanswered approvals never dispatch. A parser failure also never starts a
    // process, but is an admitted failure rather than a policy refusal. Older runs used `refused`
    // for both spawn errors and executed failures, so their execution must remain unknown.
    let decision = begin.get("decision").and_then(Value::as_str);
    let denied = matches!(decision, Some("deny" | "ask"));
    let error_kind = end.map(|end| text(end, "error_kind")).unwrap_or_default();
    let process = if tool != "runs.exec" || denied {
        ProcessExecution::NotRun
    } else {
        match end {
            Some(end) if end.get("ok").and_then(Value::as_bool) == Some(true) => {
                ProcessExecution::Ran
            }
            Some(_) => match error_kind.as_str() {
                "executed_failure" => ProcessExecution::Ran,
                "arguments" | "run_not_started" | "approval_required" => ProcessExecution::NotRun,
                _ => ProcessExecution::Unknown,
            },
            None if decision == Some("allow") => ProcessExecution::Ran,
            None => ProcessExecution::Unknown,
        }
    };
    let (status, duration_ms, outcome, refused) = match end {
        Some(end) => {
            let ok = end.get("ok").and_then(Value::as_bool).unwrap_or(false);
            let end_ms = end.get("ts_ms").and_then(Value::as_u64).unwrap_or(at_ms);
            (
                if ok { "ok" } else { "failed" },
                end_ms.saturating_sub(at_ms),
                text(end, "outcome"),
                denied || (!ok && error_kind == "refused" && tool != "runs.exec"),
            )
        }
        None => (
            "running",
            now_ms.saturating_sub(at_ms),
            String::new(),
            denied,
        ),
    };
    let action = text(begin, "args");
    let action = action
        .split_whitespace()
        .find_map(|part| part.strip_prefix("action="))
        .unwrap_or("");
    let event = begin
        .get("event")
        .and_then(Value::as_str)
        .unwrap_or("begin");
    let kind = summrise_core::RowKind::of_row(tool, Some(action), event);

    LedgerStep {
        tool: tool.to_owned(),
        args: text(begin, "args"),
        outcome,
        status: status.to_owned(),
        duration_ms,
        at_ms,
        time: panel::local_at(at_ms)
            .map(|at| at.format("%H:%M:%S").to_string())
            .unwrap_or_default(),
        refused,
        process,
        unknown: kind == summrise_core::RowKind::Unknown,
    }
}

/// The ledger's one expanded entry: `?txn` when it is among `groups`, else the working transaction,
/// else the newest. A `?txn` the given groups do not hold expands nothing: a stale link must not
/// show another transaction as if it were the named one.
#[cfg(test)]
fn expanded_id(facts: &ActivityFacts, groups: &[&LedgerGroup]) -> Option<String> {
    if let Some(selected) = &facts.selected_txn {
        return groups
            .iter()
            .any(|group| &group.id == selected)
            .then(|| selected.clone());
    }
    groups
        .iter()
        .find(|group| group.is_working())
        .or_else(|| groups.first())
        .map(|group| group.id.clone())
}

/// The session the document is about: the query's when the record knows it, else the live session
/// with an open transaction, else the newest live session, else the newest session the ledger names.
///
/// One rule, five steps. A `?session` the record does not know selects nothing: the caller says it
/// is not in this record rather than substituting another session for it.
#[cfg(test)]
pub(crate) fn selected_session(facts: &ActivityFacts) -> Option<String> {
    select_session(
        &facts.sessions,
        &facts.txns,
        facts.selected_session.as_deref(),
    )
}

/// The shared Session-selection rule: explicit known Session, working live Session, newest live
/// Session, then newest transaction-only Session. An unknown explicit id selects nothing.
#[cfg(test)]
pub(crate) fn select_session(
    sessions: &[panel::SessionFacts],
    txns: &[panel::TxnFact],
    requested: Option<&str>,
) -> Option<String> {
    if let Some(id) = requested {
        return record_names_session(sessions, txns, id).then(|| id.to_owned());
    }
    if let Some(session) = newest_live_session(sessions, true) {
        return Some(session.id.clone());
    }
    if let Some(session) = newest_live_session(sessions, false) {
        return Some(session.id.clone());
    }
    txns.iter()
        .filter(|txn| txn.session.is_some())
        .max_by(|left, right| {
            left.started_at_ms
                .cmp(&right.started_at_ms)
                .then_with(|| left.id.cmp(&right.id))
        })
        .and_then(|txn| txn.session.clone())
}

/// Whether the record knows a session: a live session's own id, or a ledger group naming it.
#[cfg(test)]
fn record_names_session(
    sessions: &[panel::SessionFacts],
    txns: &[panel::TxnFact],
    id: &str,
) -> bool {
    sessions.iter().any(|session| session.id == id)
        || txns.iter().any(|txn| txn.session.as_deref() == Some(id))
}

/// The live session with the newest `last_call_at_ms`; with `working_only`, one that has an open
/// transaction. A session with no recorded call is the oldest, and the id breaks the tie.
#[cfg(test)]
fn newest_live_session(
    sessions: &[panel::SessionFacts],
    working_only: bool,
) -> Option<&panel::SessionFacts> {
    sessions
        .iter()
        .filter(|session| session.alive)
        .filter(|session| !working_only || session.open_txn.is_some())
        .max_by(|left, right| {
            left.last_call_at_ms
                .unwrap_or(0)
                .cmp(&right.last_call_at_ms.unwrap_or(0))
                .then_with(|| left.id.cmp(&right.id))
        })
}

/// The one plural rule: `1 transaction`, `2 transactions`; `1 row`, `73 rows`.
///
/// `singular` is the whole noun phrase, so an adjective travels with it: `count_noun(1, "failed
/// call")` is `1 failed call`. Every count the page prints goes through this function; the effects
/// line is the one deliberate exception, because it names the label first and the count after it.
#[cfg(test)]
fn count_noun(count: u64, singular: &str) -> String {
    format!("{count} {}", plural_noun(count, singular))
}

/// The noun alone, plural unless the count is one: `call`/`calls`, `row`/`rows`.
///
/// For a count site that already prints its number in its own element — the machine-wide line's
/// `<b data-count-total>`, which the view script rewrites — the noun must not carry a second copy.
#[cfg(test)]
fn plural_noun(count: u64, singular: &str) -> String {
    if count == 1 {
        singular.to_owned()
    } else {
        format!("{singular}s")
    }
}

/// The work one transaction's steps did, as its expanded entry's effects line prints it.
#[derive(Clone, Copy, Debug, Default)]
#[cfg(test)]
struct Effects {
    /// `files.write` calls that ended `ok`: a failed write wrote nothing.
    files_written: usize,
    /// Successful or typed executed-failure `runs.exec` calls, plus allowed calls still running
    /// under the accepted provisional contract.
    processes_run: usize,
    /// Historical ambiguous failures and unclassified outcomes cannot establish execution.
    processes_unknown: usize,
    /// `forward.add` calls that ended `ok`: a forwarding rule was recorded. This does not prove
    /// its listener bound or is reachable. `monitor.add` is never counted here.
    ports: usize,
    /// `browser.open` calls that ended `ok`: one window per successful open.
    windows: usize,
}

/// Count a transaction's effects over its own steps — the rows its expanded entry shows in Did.
///
/// `files.read` is not an effect (a read leaves nothing), and `terminal.*` calls are session I/O,
/// not processes: neither takes a branch. The line prints all four, zero included.
#[cfg(test)]
fn effects(steps: &[LedgerStep]) -> Effects {
    let mut effects = Effects::default();
    for step in steps {
        match step.tool.as_str() {
            "files.write" if step.status == "ok" => effects.files_written += 1,
            "runs.exec" => match step.process {
                ProcessExecution::Ran => effects.processes_run += 1,
                ProcessExecution::Unknown => effects.processes_unknown += 1,
                ProcessExecution::NotRun => {}
            },
            "forward.add" if step.status == "ok" => effects.ports += 1,
            "browser.open" if step.status == "ok" => effects.windows += 1,
            _ => {}
        }
    }
    effects
}

/// The selected session's five numbers, under the goal: its transactions, the receipts' calls,
/// failures and refusals, and the successful writes its own steps show in this window.
#[cfg(test)]
struct SessionTotals {
    transactions: usize,
    calls: u64,
    failures: u64,
    refusals: u64,
    files_written: usize,
}

/// Sum the selected session's groups. Calls, failures and refusals are each retained receipt's own
/// totals; a group without a retained receipt contributes only what this window observed.
#[cfg(test)]
fn session_totals(groups: &[&LedgerGroup]) -> SessionTotals {
    let mut totals = SessionTotals {
        transactions: groups.len(),
        calls: 0,
        failures: 0,
        refusals: 0,
        files_written: 0,
    };
    for group in groups {
        if group.retained {
            totals.calls += group.calls;
            totals.failures += group.failures;
            totals.refusals += group.refusals;
        } else {
            // The plan pins this window fallback as the missing-receipt contract, even though
            // today's orphan groups carry no session and so never reach it.
            totals.calls += group.window_calls as u64;
            totals.failures += group.window_failures as u64;
            totals.refusals += group.window_refusals as u64;
        }
        totals.files_written += effects(&group.steps).files_written;
    }
    totals
}

/// The goal block: the document's title.
///
/// A session with a goal gets it as the title with its author; a session without
/// one says so in the body face; and a machine with no session says which absence it is — never a
/// transaction's purpose promoted to a goal. A selected session also gets its totals under the goal:
/// the numbers its own transactions, receipts and writes add up to, labelled as the session's so the
/// page cannot be read as repeating one transaction's counts at two scales.
#[cfg(test)]
fn goal_block(
    facts: &ActivityFacts,
    selected: Option<&str>,
    missing: Option<&str>,
    totals: Option<&SessionTotals>,
) -> Markup {
    let live = selected.and_then(|id| facts.sessions.iter().find(|session| session.id == id));
    let goal = live.and_then(|session| session.goal.as_deref());
    let state = if selected.is_none() {
        "no-session"
    } else if goal.is_some() {
        "set"
    } else if live.is_none() {
        "unavailable"
    } else {
        "none"
    };
    html! {
        section
            class="goal"
            data-goal=(state)
            data-session=[selected]
            data-missing-session=[missing]
        {
            @if state == "no-session" {
                (no_session_line(facts, missing))
            } @else if let Some(goal) = goal {
                p class="goal-label" { "GOAL OF THE SESSION" }
                h1 class="goal-title" { (goal) }
                p class="goal-meta" {
                    "Goal"
                    @if let Some(by) = live.and_then(|session| session.goal_by.as_deref()) {
                        " set by " (by)
                    }
                    @if let Some(session) = live {
                        " · " (session.kind) " " (session.id) " · "
                        (if session.alive { "live" } else { "not live" })
                        " · holder " (session.holder)
                    }
                }
                p class="goal-source" data-text-role="meta" { "An authored session goal; observed calls and receipt totals appear below." }
            } @else {
                h1 class="goal-title none" {
                    @if state == "unavailable" {
                        "The goal for this session is not retained."
                    } @else {
                        "No goal set for this session."
                    }
                }
                @if let Some(session) = live {
                    p class="goal-meta" {
                        (session.kind) " " (session.id) " · "
                        (if session.alive { "live" } else { "not live" })
                        " · holder " (session.holder)
                    }
                } @else if let Some(id) = selected {
                    p class="goal-meta" { "session " (id) " · not live" }
                }
            }
            @if let Some(totals) = totals {
                p
                    class="goal-totals"
                    title="calls, failures and refusals are the receipts' totals; files written are the successful `files.write` calls in this window."
                {
                    span class="goal-totals-label" { "Session totals" }
                    " — "
                    (count_noun(totals.transactions as u64, "transaction")) " · "
                    (count_noun(totals.calls, "call")) " · "
                    (count_noun(totals.failures, "failure")) " · "
                    (totals.refusals) " refused · "
                    (count_noun(totals.files_written as u64, "file")) " written"
                }
                p class="goal-source" data-text-role="meta" {
                    "Calls, failures and refusals are receipt totals; files written are successful writes observed in this window."
                }
            }
        }
    }
}

/// The four no-session states, each said: an unknown `?session`, an unreadable record, a record
/// with rows that names no session, and a machine where nothing has been run at all.
///
/// The statement is the document's `h1`, so the outline always starts with what the page is about —
/// the goal, or the honest reason there is none — and never with the ledger's `h2`.
#[cfg(test)]
fn no_session_line(facts: &ActivityFacts, missing: Option<&str>) -> Markup {
    let has_rows = facts
        .audit
        .as_deref()
        .is_some_and(|lines| !lines.is_empty());
    html! {
        @if let Some(id) = missing {
            h1 class="goal-missing" { "Session " (id) " is not in this record." }
        } @else if facts.audit.is_none() {
            h1 class="goal-none" { "The record is unreadable." }
            // The page has to say what it cannot know; the ledger cannot carry this sentence
            // because an unreadable record selects no session and draws no ledger.
            p class="goal-source" data-text-role="meta" {
                "The machine's audit could not be read, so this page cannot say what the session did."
            }
        } @else if has_rows {
            h1 class="goal-none" {
                "No session on this machine — the work in this record names no session."
            }
        } @else {
            h1 class="goal-none" { "No session on this machine — nothing has been run yet." }
        }
    }
}

/// The state word the ledger's chip carries. A transaction without a retained receipt may not know
/// its ending: the word lived in the receipt, so the chip says `unknown`.
#[cfg(test)]
fn ledger_state(group: &LedgerGroup) -> &str {
    if !group.retained || group.state.is_empty() {
        "unknown"
    } else {
        &group.state
    }
}

/// The receipt link's target: the transaction, and the session the document is about when one is
/// selected. Without the session, reloading re-runs [`selected_session`] and can land on another
/// session's document, so the named transaction would be neither drawn nor said to be missing.
#[cfg(test)]
fn receipt_href(txn: &str, selected: Option<&str>) -> String {
    match selected {
        Some(session) => format!("?session={session}&txn={txn}"),
        None => format!("?txn={txn}"),
    }
}

/// One transaction's line and keyboard-accessible evidence. `selected` keeps receipt links in
/// the same session; an explicit receipt deep link reveals that entry's evidence.
#[cfg(test)]
fn ledger_entry(
    group: &LedgerGroup,
    expanded: bool,
    selected: Option<&str>,
    reveal: bool,
    panel_token: &str,
) -> Markup {
    let state = ledger_state(group);
    let state_class = format!("chip ledger-chip state-{state}");
    let failures = if group.retained {
        group.failures
    } else {
        group.window_failures as u64
    };
    let refusals = if group.retained {
        group.refusals
    } else {
        group.window_refusals as u64
    };
    html! {
        article
            class="ledger-entry"
            data-txn=(group.id)
            data-expanded=(if expanded { "true" } else { "false" })
            data-state=(state)
            data-retained=(if group.retained { "true" } else { "false" })
        {
            div class="ledger-line" {
                time class="ledger-time" datetime=(group.started_utc()) title=(group.started_utc()) { (group.start_time()) }
                @if expanded {
                    h2 class="ledger-purpose" { (group.purpose_or_unknown()) }
                } @else {
                    span class="ledger-purpose" { (group.purpose_or_unknown()) }
                }
                span class=(state_class) { (state) }
                span class="ledger-spark" aria-hidden="true" {
                    @for step in &group.steps { i class=(step.spark_class()) {} }
                }
                span class="ledger-meta" {
                    @if group.retained {
                        (group.duration_text()) " · " (count_noun(group.calls, "call")) " · "
                        (count_noun(failures, "failure")) " · " (refusals) " refused · "
                        a class="ledger-receipt-link" href=(receipt_href(&group.id, selected)) { "receipt →" }
                    } @else {
                        (count_noun(group.window_calls as u64, "call"))
                        " in this window · receipt not retained · "
                        a class="ledger-receipt-link" href=(receipt_href(&group.id, selected)) { "Open recorded work →" }
                    }
                }
            }
            @if expanded && refusals > 0 {
                // A refusal is not a call that ran and failed: name it, and say why its count is
                // separate, instead of printing a failure number beside it.
                p class="current-refusal" {
                    (count_noun(refusals, "refusal")) " recorded for this work. A refused call never reaches the command."
                }
            }
            @if expanded {
                (work_observation(group))
            }
            details class="work-evidence" open[reveal] {
                summary { "Evidence — Said, Did, Left" }
                @if !expanded { (work_observation(group)) }
                (ledger_spread(group))
            }
            @if group.retained && group.is_working() {
                (panel::txn_abort_form(&group.id, panel_token))
            }
        }
    }
}

/// Display the existing Rust effects and counts without interpreting generic success as proof.
///
/// The window counts are printed only when they are not the same numbers the entry's summary line
/// already carries: a receipt's totals and the rows in the bounded window can differ, and then the
/// difference is what a reader must see. When they agree the repeated line only restated the
/// summary at a third scale, so it is left out. A group without a receipt has no totals to compare:
/// its summary line already says "<n> calls in this window", so only observed failures/refusals —
/// which the summary cannot carry — earn the line.
#[cfg(test)]
fn work_observation(group: &LedgerGroup) -> Markup {
    let counted = effects(&group.steps);
    let window_differs = group.window_calls as u64 != group.calls
        || group.window_failures as u64 != group.failures
        || group.window_refusals as u64 != group.refusals;
    let window_shows_what_the_summary_cannot =
        !group.retained && (group.window_failures > 0 || group.window_refusals > 0);
    let show_window_counts = if group.retained {
        window_differs
    } else {
        window_shows_what_the_summary_cannot
    };
    html! {
        div class="work-observation" {
            p class="effects-label" { "Observed in this work" }
            p class="effects"
                data-effects=(format!("files:{} processes:{} ports:{} windows:{}", counted.files_written, counted.processes_run, counted.ports, counted.windows))
                title="counted from the calls shown in this window"
            {
                "files " (counted.files_written) " written · processes " (counted.processes_run)
                @if counted.processes_unknown > 0 {
                    " confirmed run (" (counted.processes_unknown) " execution" (if counted.processes_unknown == 1 { "" } else { "s" }) " unknown)"
                } @else { " run" }
                " · forwarding rules recorded " (counted.ports) " · windows " (counted.windows)
            }
            @if let Some(step) = group.steps.last() {
                p class="observed" {
                    "Latest observation: " (step.time) " · " (step.tool) " · " (step.status)
                    @if !step.outcome.is_empty() { " · " (step.outcome) }
                }
            }
            @if show_window_counts {
                p class="observed" {
                    "Observed in this window: " (count_noun(group.window_calls as u64, "call")) " · "
                    (count_noun(group.window_failures as u64, "failure")) " · " (group.window_refusals) " refused"
                }
            }
        }
    }
}

/// The expanded entry: Said (the claim), Did (the observed rows), Left (the receipt or its absence).
#[cfg(test)]
fn ledger_spread(group: &LedgerGroup) -> Markup {
    html! {
        div class="ledger-spread" {
            section class="said" {
                h3 class="ledger-col-label" { "Said" }
                p class="claim-text" { "“" (group.purpose_or_unknown()) "”" }
                p class="claim-by" {
                    "Declared purpose by "
                    @if group.author.is_empty() {
                        "author not retained"
                    } @else {
                        (group.author)
                    }
                    " · "
                    time datetime=(group.started_utc()) title=(group.started_utc()) {
                        (group.start_time())
                    }
                }
                p class="claim-note" { "An authored purpose, shown in the author's own words." }
            }
            section class="did" {
                h3 class="ledger-col-label" { "Did" }
                @if group.steps.is_empty() {
                    p class="ledger-none" { "No call in this window is tagged with this transaction." }
                } @else {
                    div class="ledger-steps" {
                        @for step in &group.steps {
                            div
                                class="step"
                                data-kind=(if step.unknown { "unknown" } else { "fact" })
                                data-status=(step.status)
                            {
                                div class="step-tool" { (step.tool) }
                                @if !step.args.is_empty() {
                                    div class="step-args" { (step.args) }
                                }
                                div class="step-outcome" {
                                    @if step.status == "running" {
                                        "running"
                                    } @else if step.outcome.is_empty() {
                                        (step.status)
                                    } @else {
                                        (step.status) " · " (step.outcome)
                                    }
                                    " · " (duration_text(step.duration_ms))
                                }
                            }
                        }
                    }
                }
            }
            section class="left" {
                h3 class="ledger-col-label" { "Left" }
                @if !group.retained {
                    div class="receipt" {
                        div class="receipt-big" { "receipt not retained" }
                        p class="receipt-dim" {
                            "This transaction's calls are still in the audit, but this process holds no receipt for it (it ended before a restart, or the receipt was evicted)."
                        }
                        @if group.window_calls > 0 {
                            p class="receipt-clear" {
                                (count_noun(group.window_calls as u64, "call")) " in this window"
                                @if group.window_failures > 0 {
                                    span class="receipt-alert" {
                                        " · " (count_noun(group.window_failures as u64, "failure"))
                                    }
                                }
                            }
                        }
                    }
                } @else if group.is_working() {
                    div class="receipt" {
                        div class="receipt-big" { "No receipt yet." }
                        p class="receipt-dim" {
                            "The transaction is still working. Nothing is closed on the page until the AI commits or aborts."
                        }
                        @if group.failures > 0 || group.refusals > 0 {
                            p class="receipt-pending" {
                                (count_noun(group.failures, "failure"))
                                " so far · " (group.refusals) " refused"
                            }
                        } @else {
                            // A zero is not a warning: a clean working transaction reads calm.
                            p class="receipt-clear" { "No failures or refusals so far." }
                        }
                    }
                } @else {
                    div class="receipt" data-state=(state_name_for_receipt(group)) {
                        // The receipt's two parts: what the transaction declared, and what the
                        // device observed. The hint below compares them and adds no fact of its own.
                        p class="receipt-declared" {
                            span class="receipt-label" { "Declared" }
                            span class="receipt-big" {
                                @if group.state == "committed" { "Committed." } @else { "Aborted." }
                            }
                        }
                        @if let Some(reason) = &group.reason {
                            p class="receipt-reason" { "Reason: " (reason) }
                        }
                        p class="receipt-observed" {
                            span class="receipt-label" { "Observed" }
                            span class="receipt-summary" {
                                (count_noun(group.calls, "call")) " · "
                                (count_noun(group.failures, "failure")) " · "
                                (group.refusals) " refused · " (group.duration_text())
                            }
                        }
                        @if let Some(sentence) = drift(&group.reading()) {
                            p class="receipt-drift" {
                                span class="receipt-drift-label" { "drift" }
                                " " (sentence)
                            }
                        }
                        p class="receipt-dim" {
                            "Committed and Aborted are the author's declarations, not a verdict on the session goal. The counts are the machine's totals for the transaction; the steps beside them are the rows in this window."
                        }
                    }
                }
            }
        }
    }
}

/// The receipt's data attribute: the declared ending, never a verdict.
#[cfg(test)]
fn state_name_for_receipt(group: &LedgerGroup) -> &'static str {
    if group.state == "committed" {
        "committed"
    } else if group.state == "aborted" {
        "aborted"
    } else {
        "unknown"
    }
}

/// One row that rode no transaction: shown, and counted as unknown when this build cannot place it.
#[cfg(test)]
fn loose_row(step: &LedgerStep) -> Markup {
    html! {
        div
            class="ledger-unknown-row"
            data-kind=(if step.unknown { "unknown" } else { "fact" })
            data-status=(step.status)
        {
            time class="ledger-time" datetime=(crate::store::format_utc(step.at_ms / 1_000)) {
                (step.time)
            }
            span class="ledger-tool" { (step.tool) }
            @if !step.args.is_empty() {
                span class="ledger-args" { (step.args) }
            }
            span class="ledger-outcome" { (step.status) }
        }
    }
}

/// The machine-wide counts as the header's quiet subtitle.
///
/// It is the `.activity-counts` box the view script updates, so the `data-count-*` attributes it
/// reads live here. They are on the two `<b>`s, not on the sentence: the script replaces the text of
/// the first `[data-count-total]`, and a whole-sentence element would lose its words.
#[cfg(test)]
fn machine_line(counts: &GroupCounts) -> Markup {
    html! {
        p
            class="activity-machine activity-counts"
            data-total=(counts.total)
            data-failed=(counts.failed)
            data-window=(format!("last {AUDIT_LINES}"))
            title=(format!(
                "These counts cover the newest {AUDIT_LINES} audit lines, not every call the page has appended."
            ))
        {
            "machine-wide · "
            a href="#all-activity" { "last " (AUDIT_LINES) " audit lines" }
            " · " b data-count-total=(counts.total) { (counts.total) }
            " " (plural_noun(counts.total as u64, "call"))
            " · " b data-count-failed=(counts.failed) { (counts.failed) }
            " failed"
        }
    }
}

/// The session selector: every session the record knows, linked by `?session=`, the claim/fact legend, and
/// the record's bound. The live sessions come first; an id only a ledger group names is still a
/// session the record can select, so it is listed too.
#[cfg(test)]
fn ledger_rail(facts: &ActivityFacts, selected: Option<&str>) -> Markup {
    let rows = facts.audit.as_ref().map(Vec::len).unwrap_or(0);
    let mut known: Vec<(&str, Option<&panel::SessionFacts>)> = Vec::new();
    for session in &facts.sessions {
        known.push((session.id.as_str(), Some(session)));
    }
    for txn in &facts.txns {
        if let Some(session) = txn.session.as_deref() {
            if !known.iter().any(|(id, _)| *id == session) {
                known.push((session, None));
            }
        }
    }
    html! {
        aside class="ledger-rail local-support" aria-label="Session navigation and sources" {
            h2 class="rail-label" { "Machine sessions" }
            div class="session-selector" {
            @if known.is_empty() {
                // An unreadable record has no session list to report; saying "none" there would
                // print an unknown as an absence. A record with rows but no session names none.
                @if facts.audit.is_none() {
                    p class="rail-none" { "The session list is unavailable — the record is unreadable." }
                } @else if rows > 0 {
                    p class="rail-none" { "No session is named in this record." }
                } @else {
                    p class="rail-none" { "No session on this machine." }
                }
            } @else {
                @for (id, session) in &known {
                    @let live = session.is_some_and(|session| session.alive);
                    div class="rail-session" data-session=(id) {
                        span
                            class=(if live { "session-dot live" } else { "session-dot" })
                            aria-hidden="true"
                        {}
                        span class="rail-session-name" {
                            a
                                href=(format!("?session={id}"))
                                aria-current=[(Some(*id) == selected).then_some("page")]
                            {
                                @if let Some(session) = session {
                                    (session.kind) " " (id)
                                } @else {
                                    (id)
                                }
                            }
                        }
                        span class="rail-holder" {
                            @if let Some(session) = session {
                                (session.holder)
                            } @else {
                                "not live"
                            }
                        }
                    }
                }
            }
            }
            details class="record-guide" {
            summary { "How to read this record" }
            h3 class="rail-label" { "Sources and provenance" }
            p class="rail-legend" {
                span class="legend-swatch claim" aria-hidden="true" {}
                "claim — what the AI says it is doing"
            }
            p class="rail-legend" {
                span class="legend-swatch fact" aria-hidden="true" {}
                "fact — what the machine observed"
            }
            p class="rail-note" {
                "A transaction is one piece of work. Its receipt compares the claim with the facts; it never rewrites them."
            }
            h3 class="rail-label" { "The record" }
            p class="rail-record" data-record-rows=(rows) {
                (count_noun(rows as u64, "row")) " in this bounded tail"
            }
            p class="rail-note" {
                "The newest " (AUDIT_LINES) " audit lines. Older rows are not retained on this page."
                @if facts.truncated { " The tail is cut; older rows exist." }
            }
            p class="rail-note" {
                "A purpose and goal are authored claims; every step is a row the machine wrote."
            }
            }
        }
    }
}

/// The document's ledger: only the selected session's transactions, newest first, the working one
/// (else the newest) expanded. Everything else the machine did is secondary and lives in
/// [`other_activity`]; it is never interleaved here.
#[cfg(test)]
fn session_ledger(
    facts: &ActivityFacts,
    members: &[&LedgerGroup],
    selected: Option<&str>,
    expanded: Option<&str>,
) -> Markup {
    let Some(id) = selected else {
        return html! {};
    };
    let state = match (&facts.audit, members.is_empty()) {
        (None, _) => "unreadable",
        (Some(_), true) => "empty",
        (Some(_), false) => "rows",
    };
    let earlier: Vec<_> = members
        .iter()
        .filter(|group| expanded != Some(group.id.as_str()))
        .collect();
    let failures: u64 = earlier
        .iter()
        .map(|group| {
            if group.retained {
                group.failures
            } else {
                group.window_failures as u64
            }
        })
        .sum();
    html! {
        section id="ledger" class="ledger" data-state=(state) data-session=(id) data-transactions=(members.len()) {
            // A section label, not a run-on sentence: the session and its holder are stated once in
            // the goal meta, and "current work" is false for a committed or aborted transaction.
            h2 class="ledger-group-head" { "Transactions" }
            @if state == "unreadable" {
                p class="ledger-empty" {
                    b { "The record is unreadable." }
                    " The device's audit could not be read, so this page cannot say what the session did."
                }
            } @else if members.is_empty() {
                p class="ledger-empty" { "No transaction recorded for this session yet." }
            } @else {
                @for group in members.iter().filter(|group| expanded == Some(group.id.as_str())) {
                    (ledger_entry(group, true, Some(id), facts.selected_txn.as_deref() == Some(group.id.as_str()), &facts.panel_token))
                }
                @if !earlier.is_empty() {
                    details class="work-history" data-transactions=(earlier.len()) data-failures=(failures) {
                        summary { "Earlier work · " (count_noun(earlier.len() as u64, "transaction")) " · " (count_noun(failures, "failure")) }
                        @for group in earlier { (ledger_entry(group, false, Some(id), false, &facts.panel_token)) }
                    }
                }
            }
        }
    }
}

/// The other work on this machine — the device-scope transactions, the unreceipted transactions
/// whose scope is unknown, and the rows with no transaction. Collapsed,
/// because it is not the session's ledger; the summary says how much it holds so a reader decides.
#[cfg(test)]
fn other_activity(
    facts: &ActivityFacts,
    groups: &[&LedgerGroup],
    loose: &[LedgerStep],
    selected: Option<&str>,
) -> Markup {
    // Device-scope records this process still holds are the machine's work. An orphan read only
    // from the audit may have been session-scoped, so it is not guessed into the machine group.
    let machine: Vec<&LedgerGroup> = groups
        .iter()
        .filter(|group| group.retained)
        .copied()
        .collect();
    let unscoped: Vec<&LedgerGroup> = groups
        .iter()
        .filter(|group| !group.retained)
        .copied()
        .collect();
    let transactions = machine.len() + unscoped.len();
    if transactions == 0 && loose.is_empty() {
        return html! {};
    }
    let loose_unknown = loose.iter().filter(|step| step.unknown).count();
    let unknown = loose_unknown
        + machine
            .iter()
            .chain(unscoped.iter())
            .flat_map(|group| group.steps.iter())
            .filter(|step| step.unknown)
            .count();
    let expanded = expanded_id(facts, groups);
    // A `?txn` link into this section opens it: the page it reloads must show the entry it named.
    let opened = facts
        .selected_txn
        .as_deref()
        .is_some_and(|id| transactions > 0 && groups.iter().any(|group| group.id == id));
    let mut summary = String::from("Other activity on this machine");
    if transactions > 0 {
        summary.push_str(" · ");
        summary.push_str(&count_noun(transactions as u64, "transaction"));
    }
    if !loose.is_empty() {
        summary.push_str(" · ");
        summary.push_str(&count_noun(loose.len() as u64, "row"));
        summary.push_str(" with no transaction");
    }
    html! {
        details
            class="older-activity"
            data-group="older"
            data-transactions=(transactions)
            data-unknown=(unknown)
            open[opened]
        {
            summary { (summary) }
            p class="older-why" {
                "Not this session’s ledger: machine-scope work belongs to the console, the panel"
                " or the install door. Rows with no transaction may be session creation, exempt calls,"
                " pre-dispatch refusals or older records."
            }
            @if !machine.is_empty() {
                section class="ledger-machine" data-group="machine" {
                    h2 class="ledger-group-head" { "Machine" }
                    // The note is its own line: an inline span after a heading concatenates into
                    // one run-on sentence ("Machine the console, the panel…").
                    p class="ledger-group-note" {
                        "The console, the panel, the install door — and receipts from before this rule."
                    }
                    @for group in &machine {
                        (ledger_entry(group, expanded.as_deref() == Some(group.id.as_str()), selected, facts.selected_txn.as_deref() == Some(group.id.as_str()), &facts.panel_token))
                    }
                }
            }
            @if !unscoped.is_empty() {
                section class="ledger-unscoped" data-group="unscoped" {
                    h2 class="ledger-group-head" { "No session recorded" }
                    p class="ledger-group-note" { "The audit kept the work, not its scope." }
                    p class="ledger-note" {
                        "These transactions cannot say whether they worked on a session or on the machine: the receipt that carried the scope is not retained."
                    }
                    @for group in &unscoped {
                        (ledger_entry(group, expanded.as_deref() == Some(group.id.as_str()), selected, facts.selected_txn.as_deref() == Some(group.id.as_str()), &facts.panel_token))
                    }
                }
            }
            @if !loose.is_empty() {
                section class="ledger-unattributed" data-unknown=(loose_unknown) {
                    h3 { "Rows with no transaction · " (count_noun(loose.len() as u64, "row")) }
                    p class="ledger-note" {
                        "A row whose record carries no `txn` is not guessed into a transaction. An unclassifiable row is drawn as unknown and counted, never dropped."
                    }
                    @for step in loose {
                        (loose_row(step))
                    }
                }
            }
        }
    }
}

/// `GET /activity`: the session's document, server-rendered from the audited facts.
#[cfg(test)]
pub(crate) fn page(facts: &ActivityFacts) -> Markup {
    let rows = facts
        .audit
        .as_deref()
        .map(|audit| rows(audit, facts.now_ms, facts.boot))
        .unwrap_or_default();
    let page = page_of(&rows, None, MAX_ROWS, facts.boot, facts.truncated);
    let state = match (&facts.audit, page.rows.is_empty()) {
        (None, _) => "unreadable",
        (Some(_), true) => "empty",
        (Some(_), false) => "rows",
    };
    let counts = &page.counts;
    let turns = turns(&page.rows);
    let next = cursor_string(page.boot, page.next);
    let ledger = ledger(facts);
    let selected = selected_session(facts);
    // A `?session` the record does not know is named, not silently replaced by another session.
    let missing_session = facts
        .selected_session
        .as_deref()
        .filter(|_| selected.is_none());
    // A `?txn` the window does not hold is named, not silently replaced by another transaction.
    let missing_txn = facts
        .selected_txn
        .as_ref()
        .filter(|id| !ledger.groups.iter().any(|group| &group.id == *id));
    let other_session_txn = facts.selected_txn.as_ref().and_then(|id| {
        ledger
            .groups
            .iter()
            .find(|group| &group.id == id && group.session.is_some() && group.session != selected)
    });
    // The document's ledger is the selected session's; a group naming another session is not this
    // document's work (the rail links to it), and a group naming none is the secondary section's.
    let members: Vec<&LedgerGroup> = match &selected {
        Some(id) => ledger
            .groups
            .iter()
            .filter(|group| group.session.as_deref() == Some(id.as_str()))
            .collect(),
        None => Vec::new(),
    };
    let mut other: Vec<&LedgerGroup> = ledger
        .groups
        .iter()
        .filter(|group| group.session.is_none())
        .collect();
    // The selected session's four numbers. A machine with no session says no totals at all, and an
    // unreadable record has nothing to sum: it must not print zeros above its own honest line.
    let totals = match (&facts.audit, &selected) {
        (Some(_), Some(_)) => Some(session_totals(&members)),
        _ => None,
    };
    // The secondary section's own default entry: the working one, else the newest.
    other.sort_by(|left, right| {
        right
            .started_at_ms
            .cmp(&left.started_at_ms)
            .then_with(|| right.id.cmp(&left.id))
    });
    let session_expanded = expanded_id(facts, &members);
    let tallies = [
        ("runs", "Runs", counts.groups.runs),
        ("terminal", "Terminal", counts.groups.terminal),
        ("files", "Files", counts.groups.files),
        ("other", "Other", counts.groups.other),
    ];
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="summrise-panel" content=(facts.panel_token);
                title { "Summrise — operations" }
                style { (PreEscaped(summrise_ui::style(&format!("{STYLES}{}", panel::S5_DEVICE)))) }
            }
            body class="activity-page local-workspace" {
                (summrise_ui::device_navigation(summrise_ui::DevicePage::Activity, Markup::default()))
                div class="local-workspace-body" {
                header
                    class="activity-head local-topbar"
                    data-host=(facts.host)
                    data-version=(facts.version)
                    data-channel=(facts.channel)
                {
                    div class="activity-brand local-breadcrumb" {
                        span class="stem" data-text-role="meta" { "Local workspace" }
                        span aria-hidden="true" { "/" }
                        strong { "Activity" }
                    }
                    span
                        class="activity-pill"
                        title="This machine's own name, as the app reads it"
                    {
                        span class="dot" aria-hidden="true" {}
                        span class="host-name" { (facts.host) }
                    }
                    span class="spacer" {}
                    div class="activity-release" data-text-role="meta" {
                        span class="release-channel" { (facts.channel) }
                        " · "
                        span class="release-version" { (facts.version) }
                        " · "
                        span class="release-state" {
                            span class="dot" aria-hidden="true" {}
                            span id="activity-state" role="status" aria-live="polite" { (if facts.audit.is_some() { "live" } else { "stale · record unreadable" }) }
                        }
                        span id="activity-error" role="alert" hidden {}
                        button id="activity-reload" class="activity-reload" type="button" hidden { "Reload" }
                        " · "
                        a class="terminal-link" href="/panel#terminal" { "terminal ↗" }
                    }
                }
                main id="main" class="activity-main" tabindex="-1" {
                    div class="document" {
                        div class="local-task-layout" {
                        article class="local-primary" aria-label="Session work" {
                        div class="session-work" {
                        (goal_block(
                            facts,
                            selected.as_deref(),
                            missing_session,
                            totals.as_ref(),
                        ))
                        @if let Some(missing) = missing_txn {
                            p class="ledger-missing" data-missing-txn=(missing) {
                                b { "That transaction is not in this window." }
                                " No retained receipt, working record or audit row here names "
                                span class="mono" { (missing) }
                                ". It may have ended before this record's bound."
                            }
                        }
                        @if let Some(group) = other_session_txn {
                            @if let Some(session) = &group.session {
                                p class="ledger-missing" {
                                    "Transaction " (group.id) " belongs to session " (session) ". "
                                    a href=(format!("?session={session}&txn={}", group.id)) {
                                        "Open its session ledger."
                                    }
                                }
                            }
                        }
                        (session_ledger(
                            facts,
                            &members,
                            selected.as_deref(),
                            session_expanded.as_deref(),
                        ))
                        }
                        }
                        (ledger_rail(facts, selected.as_deref()))
                        }
                        (other_activity(facts, &other, &ledger.loose, selected.as_deref()))
                        details id="all-activity" class="transcript" {
                            summary {
                                "All activity on this machine — last " (AUDIT_LINES) " audit lines"
                            }
                            (machine_line(counts))
                            div class="activity-toolbar" {
                                @for (group, label, count) in tallies {
                                    span class="activity-count" data-group=(group) data-count=(count) {
                                        (label) " " b { (count) }
                                    }
                                }
                                span class="spacer" {}
                                select id="activity-filter" class="activity-filter" aria-label="Tool filter" {
                                    option value="all" { "All tools" }
                                    option value="runs" { "Runs" }
                                    option value="terminal" { "Terminal" }
                                    option value="files" { "Files" }
                                    option value="other" { "Other" }
                                }
                            }
                            div
                                id="feed"
                            class="activity-feed"
                            data-state=(state)
                            data-boot=(page.boot)
                            data-next=(next)
                            data-truncated[page.truncated]
                        {
                            @if state == "unreadable" {
                                p class="activity-none" {
                                    b { "The record is unreadable" }
                                    "The machine's audit could not be read."
                                }
                            } @else if state == "empty" {
                                p class="activity-none" {
                                    b { "Waiting for the AI to act" }
                                    "No call has been recorded on this machine."
                                }
                            } @else {
                                @if page.truncated {
                                    p class="activity-hint" {
                                        "The newest " (AUDIT_LINES) " lines; older calls are not shown."
                                    }
                                }
                                @for turn in &turns {
                                    section class="activity-turn" {
                                        p class="activity-turn-label" {
                                            time datetime=(turn.started) title=(turn.started) { (turn.label) }
                                        }
                                        @for row in &turn.rows {
                                            (row_markup(row))
                                        }
                                    }
                                }
                            }
                        }
                        }
                    }
                }
                footer class="activity-foot" data-text-role="meta" {
                    span { "the ledger is a fresh read · the call list polls every second" }
                    span class="ledger-window-note" {
                        "A line and its steps are the rows in this bounded window; a receipt's counts are the machine's totals for that transaction."
                    }
                    span class="spacer" {}
                    span { kbd { "f" } " follow" }
                    span { "loopback only" }
                }
                }
                script { (PreEscaped(VIEW_SCRIPT)) }
            }
        }
    }
}

/// One row, drawn from the facts [`rows`] computed. Every interpolation is escaped by `maud`.
#[cfg(test)]
fn row_markup(row: &ActivityRow) -> Markup {
    let class = format!("activity-row status-{}", row.status);
    let glyph_class = format!("activity-glyph status-{}", row.status);
    let status_class = format!("chip status-{}", row.status);
    let decision_class = format!("chip decision-{}", row.decision);
    let glyph = if row.running {
        "\u{2026}"
    } else if row.failed {
        "\u{2717}"
    } else {
        "\u{2713}"
    };

    html! {
        article
            class=(class)
            data-id=(row.id)
            data-seq=(row.seq)
            data-group=(row.group)
            data-status=(row.status)
            data-started=(row.at_ms)
            data-end-seq=(row.end_seq.map_or_else(|| "null".to_owned(), |seq| seq.to_string()))
        {
            div class="activity-line" {
                span class=(glyph_class) aria-hidden="true" { (glyph) }
                span class="activity-tool" { (row.tool) }
                @if !row.verb.is_empty() {
                    span class="activity-verb" { (row.verb) }
                }
                @if !row.decision.is_empty() {
                    span class=(decision_class) { (row.decision) }
                }
                span class=(status_class) { (row.status) }
                @if !row.args.is_empty() {
                    span class="activity-args" { (row.args) }
                }
                @if !row.outcome.is_empty() {
                    span class="chip outcome" { (row.outcome) }
                }
                span class="activity-duration" { (duration_text(row.duration_ms)) }
                time class="activity-time" datetime=(row.started) title=(row.started) {
                    (row.time)
                }
            }
            div class="activity-detail" {
                dl class="activity-kv" {
                    dt { "call" }
                    dd { "#" (row.id) }
                    dt { "decision" }
                    dd {
                        @if row.decision.is_empty() { "—" } @else { (row.decision) }
                    }
                    dt { "duration" }
                    dd class="activity-detail-duration" { (duration_text(row.duration_ms)) }
                    dt { "outcome" }
                    dd {
                        @if row.running { "running" } @else { (row.status) }
                        @if !row.outcome.is_empty() { " · " (row.outcome) }
                    }
                    @if !row.caller.is_empty() {
                        dt { "via" }
                        dd { (row.caller) }
                    }
                    @if !row.error.is_empty() {
                        dt { "error" }
                        dd { (row.error) }
                    }
                    @if !row.session.is_empty() {
                        dt { "session" }
                        dd { (row.session) }
                    }
                }
                @if !row.run_id.is_empty() {
                    details class="activity-run" data-run=(row.run_id) {
                        summary { "Run " (row.run_id) }
                        div class="activity-run-body" {}
                    }
                }
            }
        }
    }
}

/// A duration the way both Rust pages print it: milliseconds under a second, else seconds.
#[cfg(test)]
pub(crate) fn duration_text(duration_ms: u64) -> String {
    if duration_ms < 1_000 {
        format!("{duration_ms}ms")
    } else {
        format!("{:.1}s", duration_ms as f64 / 1_000.0)
    }
}

#[cfg(test)]
mod tests;

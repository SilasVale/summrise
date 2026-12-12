//! The activity page's stylesheet and view script, as the document serves them.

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

// The device workspace's live layer. The first paint remains server-rendered; this file reconciles
// bounded snapshots by call id and keeps exactly one selected Browser target casting. Audit text is
// always assigned through textContent/attributes, never parsed as HTML.
(function () {
  "use strict";

  const WORKSPACE_POLL_MS = 1_000;
  const WORKSPACE_TIMEOUT_MS = 5_000;
  // J5-A3: a poll that keeps failing must not reschedule itself forever (a rotated token would
  // poll a 403 every second). After this many consecutive failures the loop stops and says so.
  const WORKSPACE_RETRY_LIMIT = 3;
  const CAST_POLL_MS = 200;
  const SCREENSHOT_POLL_MS = 1_500;
  const BROWSER_LIST_TIMEOUT_MS = 5_000;
  const FILES_LIST_MAX_ENTRIES = 1_000;
  const FILES_REFUSALS = Object.freeze({
    unauthorized: "panel authorization was not accepted",
    loopback_only: "this panel is available only on this machine",
    bad_query: "the request was malformed",
    bad_path: "the path must stay inside the workspace",
    invalid_name: "a name in the directory cannot be listed",
    not_found: "the workspace has no such directory",
    not_a_directory: "the path is not a directory",
    too_many_entries: "the directory has too many entries to list",
  });
  // The preview endpoint has its own documented vocabulary. Its messages never echo the device's
  // refusal detail, which may carry a host path or a byte dump.
  const FILES_PREVIEW_REFUSALS = Object.freeze({
    unauthorized: "panel authorization was not accepted",
    loopback_only: "this panel is available only on this machine",
    bad_query: "the request was malformed",
    bad_path: "the path must stay inside the workspace",
    outside_workspace: "the path resolves outside the workspace",
    not_found: "the workspace has no such file",
    not_text: "the file is not UTF-8 text",
    too_large: "the file is too large to preview",
    files_unavailable: "the workspace could not be read",
  });
  const FILES_PREVIEW_MAX_BYTES = 64 * 1024;
  const FILES_PREVIEW_LOADING = "Loading workspace preview…";
  const byId = (id) => document.getElementById(id);
  const tokenMeta = document.querySelector('meta[name="summrise-panel"]');
  const activity = byId("workspace-events");
  // P8: the update check is a real POST. Disable the control while it is in flight so a double
  // submit cannot start two checks, say what is happening in the polite status line, and restore
  // the control when the page comes back from the update page or the bfcache.
  const updateForm = document.querySelector("form[action='/api/panel/update']");
  const updateButton = byId("update-now");
  const updateStatus = byId("update-status");
  if (updateForm && updateButton) {
    const updateLabel = updateButton.textContent;
    updateForm.addEventListener("submit", () => {
      updateButton.disabled = true;
      updateButton.setAttribute("aria-busy", "true");
      updateButton.textContent = "Checking for updates…";
      if (updateStatus) {
        updateStatus.hidden = false;
        updateStatus.textContent = "Checking for updates…";
      }
    });
    window.addEventListener("pageshow", () => {
      updateButton.disabled = false;
      updateButton.removeAttribute("aria-busy");
      updateButton.textContent = updateLabel;
      if (updateStatus) {
        updateStatus.hidden = true;
        updateStatus.textContent = "";
      }
    });
  }
  if (!tokenMeta || !activity) return;

  const sessionSelect = byId("session-select");
  const requestedSession = new URLSearchParams(window.location.search).get("session");
  const selectedSession = requestedSession || sessionSelect?.value || "machine";
  const followButton = byId("follow-current");
  const workspaceStatus = byId("workspace-status");
  const tabs = [...document.querySelectorAll("#live-tabs [data-view]")];
  const terminalPane = byId("terminal-pane");
  const browserPane = byId("browser-pane");
  const filesPane = byId("files-pane");
  const filesBreadcrumbs = byId("files-breadcrumbs");
  const filesStatus = byId("files-status");
  const filesRetry = byId("files-retry");
  const filesList = byId("files-list");
  const filesPreviewPane = byId("files-preview-pane");
  const filesPreviewStatus = byId("files-preview-status");
  const filesPreviewText = byId("files-preview-text");
  const filesPreviewClose = byId("files-preview-close");
  const fileDiffPane = byId("file-diff-pane");
  const fileDiffStatus = byId("file-diff-status");
  const fileDiffText = byId("file-diff-text");
  const fileDiffClose = byId("file-diff-close");
  const opsPane = byId("ops-pane");
  const opsList = byId("ops-list");
  const opsStatus = byId("ops-status");
  const targetSelect = byId("browser-targets");
  const address = byId("browser-address");
  const addressHint = byId("browser-address-hint");
  const frame = byId("browser-frame");
  const placeholder = byId("browser-placeholder");
  const operation = byId("browser-operation");
  const browserStatus = byId("browser-status");
  const frameTime = byId("browser-frame-time");

  let follow = followButton?.getAttribute("aria-pressed") === "true";
  let currentView = tabs.find((tab) => tab.getAttribute("aria-selected") === "true")?.dataset.view || "terminal";
  let latestView = null;
  let retired = false;
  let workspaceTimer = null;
  let workspaceInFlight = false;
  let workspaceGeneration = 0;
  let workspaceFlight = 0;
  let latestBrowserEventSignature = null;
  let browserVisible = !browserPane?.hidden;
  let filesVisible = !filesPane?.hidden;
  let filesPath = "";
  let filesPendingPath = "";
  let filesGeneration = 0;
  // Preview state is local to the Files pane. A retire on path change, tab change or pagehide makes
  // an answer already in flight unable to repopulate the pane.
  let previewGeneration = 0;
  let previewButton = null;
  let lastGoodPreview = null;
  // Diff state is scoped to the Files pane like the preview. A retire on tab change, session change
  // or pagehide makes an answer already in flight unable to repopulate the pane.
  let diffGeneration = 0;
  let diffButton = null;
  let lastGoodDiff = null;
  let opsVisible = Boolean(opsPane && !opsPane.hidden);
  let opsSession = selectedSession;
  let opsGeneration = 0;
  let opsTimer = null;
  let opsInFlight = false;
  let opsFlight = 0;
  let browserTargets = [];
  let selectedTarget = "";
  let browserStopped = false;
  let addressDirty = false;
  let addressFocused = false;
  let addressEditSequence = 0;
  let browserGeneration = 0;
  let castGeneration = 0;
  let castTimer = null;
  const castRequests = new Map();
  let screenshotTimer = null;
  const screenshotRequests = new Map();
  let lastScreenshotAt = 0;
  let screenshotFallback = false;
  let browserActionGeneration = 0;
  let browserActionQueue = Promise.resolve();

  function panelToken() {
    return tokenMeta.content;
  }

  async function call(path, options = {}, timeoutMs = 0) {
    const controller = timeoutMs > 0 ? new AbortController() : null;
    const timer = controller ? window.setTimeout(() => controller.abort(), timeoutMs) : null;
    try {
      const response = await fetch(path, {
        ...options,
        ...(controller ? { signal: controller.signal } : {}),
        headers: {
          "x-summrise-panel": panelToken(),
          ...(options.headers || {}),
        },
      });
      let answer;
      try {
        answer = await response.json();
      } catch (error) {
        if (!response.ok) throw new Error(`HTTP ${response.status}`);
        throw error;
      }
      if (!response.ok) {
        const code = typeof answer?.error === "string" ? answer.error : `HTTP ${response.status}`;
        throw new Error(code);
      }
      return answer || {};
    } catch (error) {
      if (controller?.signal.aborted) throw new Error("request timed out");
      throw error;
    } finally {
      if (timer) window.clearTimeout(timer);
    }
  }

  function statusLabel(status) {
    switch (status) {
      case "running": return "Working";
      case "ok": return "Done";
      case "failed": return "Failed";
      case "refused": return "Refused";
      default: return "Unknown";
    }
  }

  function statusClass(status) {
    if (status === "ok") return "chip ok";
    if (status === "failed") return "chip fail";
    return "chip warn";
  }

  // The Operations pane's pure renderer. It reads only the bounded OperationSummary wire fields:
  // never arguments, URLs or raw outcome text, which stay out of the rendered row. Statuses keep
  // their own wording; a refusal or failure is never relabelled as success, and an unknown id is
  // never replaced with another Session's rows.
  function operationRow() {
    const row = document.createElement("li");
    row.className = "ops-row";
    const time = document.createElement("time");
    time.className = "ops-time";
    const summary = document.createElement("div");
    summary.className = "ops-summary";
    const group = document.createElement("span");
    group.className = "ops-group";
    const sentence = document.createElement("p");
    const status = document.createElement("span");
    status.className = "chip";
    summary.append(group, sentence);
    row.append(time, summary, status);
    return row;
  }

  function operationsStatus(view) {
    const count = view.operations.length;
    if (view.missing_session) return "No matching work session. No other Session was used.";
    if (count === 0) {
      return view.machine_work
        ? "No operations recorded in Machine work."
        : "No operations recorded for this Session.";
    }
    if (view.truncated) return "Showing the newest 50 operations in this bounded view.";
    return `${count} ${count === 1 ? "operation" : "operations"} in this view.`;
  }

  function renderOperations(view) {
    if (!view || !Array.isArray(view.operations)) throw new Error("invalid operations snapshot");
    if (!opsList) return null;
    const retained = new Set();
    for (const row of view.operations) {
      if (!row || typeof row.key !== "string" || !row.key) {
        throw new Error("operations row is missing its v1 key");
      }
      if (retained.has(row.key)) throw new Error(`operations row key is duplicated: ${row.key}`);
      retained.add(row.key);
    }
    const existing = new Map(
      [...opsList.querySelectorAll(".ops-row")].map((row) => [row.dataset.opKey, row])
    );
    view.operations.forEach((op, index) => {
      const row = existing.get(op.key) || operationRow();
      row.dataset.opId = String(op.id);
      row.dataset.opKey = op.key;
      row.dataset.tool = typeof op.tool === "string" ? op.tool : "unknown";
      row.dataset.status = typeof op.status === "string" ? op.status : "unknown";
      const time = row.querySelector(".ops-time");
      time.textContent = typeof op.time === "string" ? op.time : "";
      if (Number.isFinite(op.at_ms) && op.at_ms >= 0) {
        try {
          const instant = new Date(op.at_ms).toISOString();
          time.dateTime = instant;
          time.title = instant;
        } catch {
          time.removeAttribute("datetime");
          time.removeAttribute("title");
        }
      }
      row.querySelector(".ops-group").textContent = typeof op.group === "string" ? op.group : "other";
      row.querySelector(".ops-summary p").textContent = typeof op.summary === "string" ? op.summary : "";
      const status = row.querySelector(".chip");
      status.textContent = statusLabel(row.dataset.status);
      if (opsList.children[index] !== row) opsList.insertBefore(row, opsList.children[index] || null);
    });
    for (const row of [...opsList.children]) {
      if (!retained.has(row.dataset.opKey)) row.remove();
    }
    opsList.hidden = view.operations.length === 0;
    if (opsStatus) {
      // A polite live region rewritten by the 1 s poll must change only when the state does,
      // otherwise AT re-announces the same sentence every second.
      const text = operationsStatus(view);
      const state = view.missing_session ? "missing"
        : view.operations.length === 0 ? "empty" : "success";
      if (opsStatus.textContent !== text) opsStatus.textContent = text;
      if (opsStatus.dataset.state !== state) opsStatus.dataset.state = state;
    }
    return opsList;
  }

  function setWorkspaceStatus(text, disconnected) {
    if (!workspaceStatus) return;
    // The default "Live" state stays in the accessibility tree but out of sight, so the Live view
    // head carries one state concept (the follow toggle). Any other state is a visible status chip.
    const idle = text === "Live" && !disconnected;
    const className = idle
      ? "chip ok workspace-status-chip is-idle"
      : `chip ${disconnected ? "warn" : "ok"} workspace-status-chip is-alert`;
    // This is a polite live region rewritten by the 1 s poll: writing the same state again would
    // make AT re-announce it every second, so write only on an actual transition.
    if (workspaceStatus.textContent === text && workspaceStatus.className === className) return;
    workspaceStatus.textContent = text;
    workspaceStatus.className = className;
  }

  function evidenceCell(row, name, value, hidden = false) {
    const dd = row.querySelector(`[data-evidence="${name}"]`);
    if (!dd) return;
    dd.textContent = value;
    dd.hidden = hidden;
    const index = ["tool", "arguments", "outcome", "transaction"].indexOf(name);
    const dt = dd.parentElement?.children?.[index * 2];
    if (dt?.tagName === "DT") dt.hidden = hidden;
  }

  function ensureEvidence(row) {
    if (row.querySelector("[data-evidence]")) return;
    const details = document.createElement("details");
    details.className = "workspace-event-evidence";
    const summary = document.createElement("summary");
    summary.textContent = "Evidence";
    const list = document.createElement("dl");
    for (const name of ["Tool", "Arguments", "Outcome", "Transaction"]) {
      const term = document.createElement("dt");
      const description = document.createElement("dd");
      term.textContent = name;
      description.dataset.evidence = name.toLowerCase();
      if (name === "Transaction") {
        term.hidden = true;
        description.hidden = true;
      }
      list.append(term, description);
    }
    details.append(summary, list);
    row.append(details);
  }

  function createEventRow(event) {
    const row = document.createElement("li");
    row.className = "workspace-event";
    row.dataset.eventId = String(event.id);
    row.dataset.eventKey = event.key;
    const time = document.createElement("time");
    time.className = "workspace-event-time";
    const summary = document.createElement("div");
    summary.className = "workspace-event-summary";
    const group = document.createElement("span");
    group.className = "workspace-event-group";
    const sentence = document.createElement("p");
    const status = document.createElement("span");
    status.className = "chip";
    summary.append(group, sentence);
    row.append(time, summary, status);
    ensureEvidence(row);
    return row;
  }

  function updateEventRow(row, event) {
    row.dataset.eventId = String(event.id);
    row.dataset.eventKey = event.key;
    row.dataset.group = typeof event.group === "string" ? event.group : "other";
    row.dataset.status = typeof event.status === "string" ? event.status : "unknown";
    if (typeof event.session === "string" && event.session) row.dataset.session = event.session;
    else delete row.dataset.session;
    if (typeof event.txn === "string" && event.txn) row.dataset.txn = event.txn;
    else delete row.dataset.txn;

    const time = row.querySelector(".workspace-event-time");
    if (typeof event.time === "string") time.textContent = event.time;
    if (Number.isFinite(event.at_ms) && event.at_ms >= 0) {
      try {
        const instant = new Date(event.at_ms).toISOString();
        time.dateTime = instant;
        time.title = instant;
      } catch {
        time.removeAttribute("datetime");
        time.removeAttribute("title");
      }
    }
    row.querySelector(".workspace-event-group").textContent = typeof event.group === "string" ? event.group : "other";
    row.querySelector(".workspace-event-summary p").textContent = typeof event.summary === "string" ? event.summary : "";
    const status = row.querySelector(".chip");
    status.className = statusClass(row.dataset.status);
    status.textContent = statusLabel(row.dataset.status);
    ensureEvidence(row);
    evidenceCell(row, "tool", typeof event.tool === "string" ? event.tool : "unknown");
    evidenceCell(row, "arguments", typeof event.args === "string" && event.args ? event.args : "(none recorded)");
    evidenceCell(row, "outcome", typeof event.outcome === "string" && event.outcome ? event.outcome : "not recorded");
    const hasTxn = typeof event.txn === "string" && event.txn;
    evidenceCell(row, "transaction", hasTxn || "not recorded", !hasTxn);
  }

  function validateEventKeys(events) {
    const retained = new Set();
    for (const event of events) {
      if (!event || typeof event.key !== "string" || !event.key) {
        throw new Error("workspace event is missing its v1 key");
      }
      if (retained.has(event.key)) {
        throw new Error(`workspace event key is duplicated: ${event.key}`);
      }
      retained.add(event.key);
    }
    return retained;
  }

  function reconcileEvents(events, retained = validateEventKeys(events)) {
    let list = activity.querySelector(".workspace-event-list");
    if (!list) {
      list = document.createElement("ol");
      list.className = "workspace-event-list";
      list.id = "workspace-event-list";
      const scroll = document.createElement("div");
      scroll.className = "workspace-event-scroll";
      scroll.append(list);
      // SSR places the region above the state explanation and the End button; a poll that first
      // meets a populated window after an empty/unreadable paint must take that same place, or the
      // operations would land below the controls again.
      const follower = activity.querySelector(".workspace-session-summary") || byId("session-end");
      if (follower) activity.insertBefore(scroll, follower);
      else activity.append(scroll);
    }
    const existing = new Map([...list.querySelectorAll("[data-event-key]")].map((row) => [row.dataset.eventKey, row]));
    events.forEach((event, index) => {
      const row = existing.get(event.key) || createEventRow(event);
      updateEventRow(row, event);
      if (list.children[index] !== row) list.insertBefore(row, list.children[index] || null);
    });
    for (const row of [...list.children]) {
      if (!retained.has(row.dataset.eventKey)) row.remove();
    }
    list.hidden = events.length === 0;
    markBoundedList();
    return list;
  }

  // The bounded event list scrolls, but a cut row at the card edge is only a scroll affordance when
  // the reader can tell more exists. The wrapper's bottom fade is switched on by measurement, so it
  // never dims the last row of a list that already shows everything, and it clears at the end.
  //
  // The clipped rows are also reachable without a pointer: the list is its own scroll container, so
  // the keyboard can page through it once it is focusable. Focusability is measured, not fixed: the
  // list gets tabindex="0" only while it actually clips rows, and loses it when the rows fit. A list
  // that already shows everything is not an interactive region, so it must not add a Tab stop that
  // does nothing; below 900px the stylesheet drops the max-height, the measurement sees no clip, and
  // the narrow layout never gains a stop. The description is not measured: whenever the bounds note
  // that explains the bounded window is visible, the region points at it with aria-describedby — the
  // same rule SSR applies — so a truncated-but-fitting list keeps the description it was first
  // painted with instead of losing it on the first measurement.
  // The clip can change without a resize, a scroll or a poll: opening a row's Evidence <details>
  // grows the list's content until the region clips (or un-clipping when it collapses), and a
  // disconnected poll never re-measures. Two listeners cover that: a capture-phase `toggle` sees
  // every details toggle in the region (`toggle` does not bubble), and a ResizeObserver sees the
  // same content change as a box change while the list is still unbounded. Both re-run the
  // measurement, so the Tab stop and the fade cannot stay stale. ResizeObserver is optional — the
  // toggle listener alone keeps the rule honest — so environments without it still measure.
  let boundedObserver = null;
  let boundedObserverList = null;
  let boundedToggleBound = false;

  function watchBoundedList(list) {
    if (!list) return;
    if (!boundedToggleBound) {
      activity.addEventListener("toggle", markBoundedList, true);
      boundedToggleBound = true;
    }
    if (typeof ResizeObserver !== "function") return;
    if (boundedObserver && boundedObserverList === list) return;
    if (boundedObserver?.disconnect) boundedObserver.disconnect();
    boundedObserver = new ResizeObserver(markBoundedList);
    boundedObserver.observe(list);
    boundedObserverList = list;
  }

  function markBoundedList() {
    const list = activity.querySelector(".workspace-event-list");
    watchBoundedList(list);
    const scroll = list?.closest?.(".workspace-event-scroll");
    if (!scroll || !list || typeof list.scrollHeight !== "number") return;
    const fits = !!list.hidden || list.scrollHeight - list.clientHeight <= 1;
    const more = !fits && list.scrollHeight - list.scrollTop - list.clientHeight > 1;
    // Scroll re-measures every frame, so write only transitions: an unchanged attribute value is
    // attribute churn, and the measured rule changes far less often than the scroll position does.
    const scrollable = more ? "true" : "false";
    if (scroll.dataset && scroll.dataset.scrollable !== scrollable) scroll.dataset.scrollable = scrollable;
    const tabindex = fits ? null : "0";
    if (list.getAttribute("tabindex") !== tabindex) {
      if (tabindex === null) list.removeAttribute("tabindex");
      else list.setAttribute("tabindex", tabindex);
    }
    const bounded = byId("workspace-bounded");
    const describedby = bounded && !bounded.hidden ? "workspace-bounded" : null;
    if (list.getAttribute("aria-describedby") !== describedby) {
      if (describedby === null) list.removeAttribute("aria-describedby");
      else list.setAttribute("aria-describedby", describedby);
    }
  }

  function setEmptyState(kind, sessionScoped) {
    // AI Ops UI §6: closed E1–E7 keys and exact copy. Defined here so the render helpers stay a
    // single extractable slice (the poll only needs E1/E5/E3; the rest are server-rendered).
    const EMPTY_COPY = Object.freeze({
      E1: "No call has been recorded on this machine yet.",
      E2: "Only steps the machine reported itself. No calls through the console were recorded in this window.",
      E3: "The activity record could not be read. Nothing is shown until it is available.",
      E4: "Showing newest 200 records · older not retained",
      E5: "No steps match these filters.",
      E6: "No managed Chrome pack on this machine. Install the pack to see a live viewport.",
      E7: "No live session on this machine. Open a pty or serial session to start.",
    });
    const EMPTY_ACTION = Object.freeze({
      E1: "Open Activity", E2: "Show reported only", E3: "Retry", E4: "Open full audit",
      E5: "Clear filters", E6: "How to install", E7: "New session",
    });
    for (const id of ["workspace-empty", "workspace-unreadable"]) {
      const note = byId(id);
      if (note) note.hidden = id !== kind;
    }
    // One closed E1–E7 copy per key. SSR renders the structured empty state; a poll that empties
    // the list updates its one sentence in place and tags the key, never a near-synonym or a grey
    // dot. `sessionScoped` only decides which key applies, not a second wording.
    const key = kind === "workspace-unreadable" ? "E3" : sessionScoped ? "E5" : "E1";
    if (kind && byId(kind)) {
      const note = byId(kind);
      const inner = note.querySelector?.("[data-empty-key]") || note;
      inner.dataset.emptyKey = key;
      const sentence = inner.querySelector?.("p") || inner;
      sentence.textContent = EMPTY_COPY[key];
      const action = inner.querySelector?.("a");
      if (action) action.textContent = EMPTY_ACTION[key];
    }
    if (kind && !byId(kind)) {
      const note = document.createElement("p");
      note.className = "workspace-note none";
      note.id = kind;
      note.setAttribute("role", "alert");
      note.setAttribute("data-empty-key", key);
      note.textContent = EMPTY_COPY[key];
      // The note stands in for the state region, which SSR renders above the explanation and End
      // button. Append-at-end would put a created note below those controls.
      const follower = activity.querySelector(".workspace-session-summary") || byId("session-end");
      if (follower) activity.insertBefore(note, follower);
      else activity.append(note);
    }
    const list = activity.querySelector(".workspace-event-list");
    if (list) list.hidden = kind !== null;
  }

  // SSR omits the counts row while the audit is unreadable, so unknown is never printed as zero.
  // A row therefore cannot be found by a later readable poll unless the poll creates it, mirroring
  // setEmptyState's creation-on-demand notes. It takes SSR's new place directly under the session
  // bar: before the bounded note, the state region (unreadable/empty note or event scroll), the
  // session explanation and the End button. Any .workspace-note is not an anchor — the missing-
  // Session alert is one too, and it now lives below the operations, so anchoring on it would push
  // the row under the work instead of above it.
  function ensureCountsRow() {
    let counts = activity.querySelector(".workspace-counts");
    if (counts) return counts;
    counts = document.createElement("p");
    counts.className = "workspace-counts";
    counts.append(document.createElement("span"), document.createElement("span"), document.createElement("span"));
    const anchor = byId("workspace-bounded")
      || byId("workspace-unreadable")
      || byId("workspace-empty")
      || activity.querySelector(".workspace-event-scroll")
      || activity.querySelector(".workspace-event-list")
      || activity.querySelector(".workspace-session-summary")
      || byId("session-end");
    if (anchor) activity.insertBefore(counts, anchor);
    else activity.append(counts);
    return counts;
  }

  function renderWorkspace(view) {
    if (!view || !Array.isArray(view.events)) throw new Error("invalid workspace snapshot");
    const retained = validateEventKeys(view.events);
    // A named-but-absent Session suppresses the empty note: neither scope's claim is knowable, and
    // the alert above already says no other Session was substituted.
    if (view.audit_unreadable) setEmptyState("workspace-unreadable", false);
    // An empty note claims the whole view recorded nothing, which is only honest when the window's
    // count is zero too. A mixed snapshot (positive count, zero rendered rows) still renders the list.
    else if (view.events.length === 0 && view.counts?.calls === 0 && !view.missing_session) setEmptyState("workspace-empty", view.selected_session !== null);
    else setEmptyState(null, false);
    reconcileEvents(view.events, retained);

    // The counts are over a bounded audit window. An unreadable audit has no counts to report, so
    // the row is hidden rather than printing a confident "0" beside "The device's audit could not
    // be read.": unknown must not be displayed as zero. An unreadable page has no row at all, so a
    // later readable poll has to create it; an unreadable poll never does.
    const unreadable = view.audit_unreadable === true;
    const counts = unreadable ? activity.querySelector(".workspace-counts") : ensureCountsRow();
    if (counts) {
      counts.hidden = unreadable;
      if (!counts.hidden && view.counts) {
        const calls = Number.isFinite(view.counts.calls) ? view.counts.calls : 0;
        const failures = Number.isFinite(view.counts.failures) ? view.counts.failures : 0;
        const refusals = Number.isFinite(view.counts.refusals) ? view.counts.refusals : 0;
        const values = [`${calls} ${calls === 1 ? "call" : "calls"}`, `${failures} failures`, `${refusals} refused`];
        [...counts.children].forEach((node, index) => { if (values[index]) node.textContent = values[index]; });
      }
    }

    let bounded = byId("workspace-bounded");
    if (view.truncated && !bounded) {
      bounded = document.createElement("p");
      bounded.className = "workspace-note";
      bounded.id = "workspace-bounded";
      // SSR nests the note between the counts row and the list; a poll that first meets a bounded
      // window takes that same place so the explanation stays beside the counts it describes.
      const anchor = byId("workspace-unreadable")
        || byId("workspace-empty")
        || activity.querySelector(".workspace-event-scroll")
        || activity.querySelector(".workspace-event-list")
        || activity.querySelector(".workspace-session-summary")
        || byId("session-end");
      if (anchor) activity.insertBefore(bounded, anchor);
      else activity.append(bounded);
    }
    if (bounded) {
      bounded.hidden = !view.truncated;
      if (!bounded.hidden) {
        // Both numbers come from this one snapshot: counts cover the window, rows are the capped
        // page. Every 1s poll rewrites the note, so it cannot drift from the counts above the list.
        const calls = Number.isFinite(view.counts?.calls) ? view.counts.calls : 0;
        const rendered = view.events.length;
        bounded.textContent = calls > rendered
          ? `Newest ${rendered} of ${calls} calls in this window.`
          : `${calls} calls in this window.`;
      }
    }
    // The reconcile above measured before this render created or hid the bounds note that describes
    // the region; measure again now that the description exists.
    markBoundedList();

    const latest = view.events[0];
    latestView = latest?.tool?.startsWith("browser.") ? "browser"
      : latest?.tool?.startsWith("terminal.") ? "terminal" : null;
    const browserEvent = view.events.find((event) => event.tool?.startsWith("browser."));
    if (browserEvent) {
      const signature = JSON.stringify({
        id: String(browserEvent.id),
        status: typeof browserEvent.status === "string" ? browserEvent.status : "",
        outcome: typeof browserEvent.outcome === "string" ? browserEvent.outcome : "",
      });
      if (signature !== latestBrowserEventSignature) {
        latestBrowserEventSignature = signature;
        operation.textContent = typeof browserEvent.summary === "string" && browserEvent.summary
          ? browserEvent.summary : browserEvent.tool;
        if (browserVisible) void listTargets(selectedTarget);
      }
    }
    if (follow && latestView) showView(latestView);
    setWorkspaceStatus("Live", false);
  }

  // The Browser Address field is the operator's pending navigation target, not an echo of the
  // selected tab. Live target-list renders and tab switches may prefill it only while they cannot
  // replace unsynced operator input: an edit marks the field dirty, a focused field is left alone
  // under the caret, and a dirty field keeps the operator's text until an Open/Navigate success
  // releases the edit that submission captured. The release token is the edit sequence, not the
  // field text: an older success must not release a newer edit even when that edit trims to the
  // submitted text, and text typed while the request is in flight stays guarded. Blur must NOT
  // release a dirty field: a click on Open/Navigate blurs the input before the click handler reads
  // it, so releasing there would let a render in that window replace the URL about to be submitted.
  // A clean field tracks the selection again on the next render, and blurring a clean field
  // immediately catches it up.
  function prefillAddress() {
    if (!address || addressDirty || addressFocused) return;
    const selected = browserTargets.find((target) => target.id === selectedTarget);
    if (selected && typeof selected.url === "string") address.value = selected.url;
  }

  // The hint is SSR's empty polite live region (described by the input): filling it announces that a
  // manual edit stopped the field tracking the selected tab; clearing it on release keeps an
  // untouched field silent. Rewriting the same sentence on every keystroke makes some assistive
  // technology queue one polite announcement per character, so write only on a real transition.
  function syncAddressCue() {
    if (!addressHint) return;
    const text = addressDirty
      ? "Address edited; it will not follow the selected tab until you open or navigate."
      : "";
    if (addressHint.textContent === text) return;
    addressHint.textContent = text;
  }

  function markAddressEdited() {
    addressEditSequence += 1;
    // Clearing the field releases the guard: there is no pending input worth protecting, and the
    // submit handlers ignore empty values, so nothing could ever release it later. A live render
    // cannot fight the operator because prefill stays focus-blocked while the field is focused, and
    // blurring the released (clean) field re-syncs it to the selected tab per the documented rule.
    addressDirty = Boolean(address && address.value.trim());
    syncAddressCue();
  }

  function focusAddress() {
    addressFocused = true;
  }

  function blurAddress() {
    addressFocused = false;
    if (!addressDirty) prefillAddress();
  }

  // A successful Open/Navigate releases only the edit sequence it captured when it was sent: an
  // older success cannot release text typed after it was submitted.
  function releaseAddress(edit) {
    if (edit !== addressEditSequence) return;
    addressDirty = false;
    syncAddressCue();
  }

  // A tab switch is an operator action, but it must not silently discard an Address edit the
  // operator is still holding: the guarded prefill updates a clean field and keeps a dirty one.
  function selectTarget(id) {
    const previous = selectedTarget;
    selectedTarget = id;
    stopCast(previous);
    clearFrame();
    prefillAddress();
    if (selectedTarget) scheduleCast();
  }

  function submitOpen(url) {
    const edit = addressEditSequence;
    return browserAction("/api/panel/browser/open", { url, session: selectedSession }, (answer) => {
      browserStopped = false;
      releaseAddress(edit);
      return `Opened ${answer.target || "a new tab"}.`;
    });
  }

  function submitNavigate(url) {
    const edit = addressEditSequence;
    return browserAction("/api/panel/browser/navigate", { target: selectedTarget, url, session: selectedSession }, () => {
      releaseAddress(edit);
      return "Navigated the selected tab.";
    });
  }

  // R10-365 / perf: the Overview landing has no workspace pane. Do not fetch, poll or re-render a
  // hidden feed there; and skip a render whose projected signature has not changed.
  function workspaceActive() {
    // The outer view pane's `hidden` is server-selected and never toggled by the live tabs; the
    // Live tabs toggle inner tabpanels. Read the server-selected view instead, so Work/Activity/
    // Live keep polling while Overview and Machine do no work at all.
    const view = document.body?.dataset?.machineView;
    // A DOM without the server's view marker (isolated fixture harnesses) keeps the historical
    // polling behaviour; the real Overview page always carries data-machine-view="overview".
    if (!view) return true;
    return view === 'work' || view === 'activity' || view === 'live';
  }
  let lastWorkspaceSignature = null;
  // J5-A3: consecutive failed polls. Reset by a success (or a new selection), and never allowed
  // to grow past WORKSPACE_RETRY_LIMIT because the loop stops rescheduling at the limit.
  let workspaceFailures = 0;

  async function pollWorkspace() {
    if (retired || workspaceInFlight || !workspaceActive()) return;
    workspaceInFlight = true;
    const generation = workspaceGeneration;
    const flight = ++workspaceFlight;
    try {
      const query = new URLSearchParams({ session: selectedSession, limit: "50" });
      const view = await call(`/api/panel/workspace?${query}`, {}, WORKSPACE_TIMEOUT_MS);
      if (!retired && generation === workspaceGeneration) {
        workspaceFailures = 0;
        // Include the whole projection (goal, session state, counts, rows): a same-events poll
        // whose goal changed is not a no-op and must still paint. Only an identical projection
        // is skipped.
        const signature = JSON.stringify(view);
        if (signature !== lastWorkspaceSignature) {
          lastWorkspaceSignature = signature;
          renderWorkspace(view);
        }
      }
    } catch {
      if (!retired && generation === workspaceGeneration) {
        workspaceFailures += 1;
        setWorkspaceStatus(
          workspaceFailures >= WORKSPACE_RETRY_LIMIT
            ? "Live updates stale. Reload to retry."
            : `Live updates disconnected · retry ${workspaceFailures}/${WORKSPACE_RETRY_LIMIT}`,
          true,
        );
      }
    } finally {
      if (flight === workspaceFlight) {
        workspaceInFlight = false;
        // The retry is bounded: at the limit the status says the feed is stale and the next
        // attempt belongs to the operator's reload, not to another timer.
        if (!retired && workspaceFailures < WORKSPACE_RETRY_LIMIT) {
          workspaceTimer = window.setTimeout(pollWorkspace, WORKSPACE_POLL_MS);
        }
      }
    }
  }

  function refreshWorkspace() {
    workspaceGeneration += 1;
    workspaceFlight += 1;
    workspaceInFlight = false;
    workspaceFailures = 0;
    if (workspaceTimer) window.clearTimeout(workspaceTimer);
    workspaceTimer = null;
    void pollWorkspace();
  }

  // Operations polls only while its tab is visible. The generation and the session it captured
  // both guard the response: a late answer from before a Session change or a tab change is dropped
  // instead of being shown under a different scope.
  async function pollOps() {
    if (retired || !opsVisible || opsInFlight) return;
    opsInFlight = true;
    const generation = opsGeneration;
    const session = opsSession;
    const flight = ++opsFlight;
    try {
      const query = new URLSearchParams({ session, limit: "50" });
      const view = await call(`/api/panel/ops?${query}`, {}, WORKSPACE_TIMEOUT_MS);
      if (!retired && opsVisible && generation === opsGeneration && session === opsSession) {
        renderOperations(view);
      }
    } catch {
      if (!retired && opsVisible && generation === opsGeneration && session === opsSession && opsStatus) {
        const text = "Operations could not be loaded. Check the machine connection, then retry.";
        if (opsStatus.textContent !== text) opsStatus.textContent = text;
        if (opsStatus.dataset.state !== "failed") opsStatus.dataset.state = "failed";
      }
    } finally {
      if (flight === opsFlight) {
        opsInFlight = false;
        if (!retired && opsVisible) opsTimer = window.setTimeout(pollOps, WORKSPACE_POLL_MS);
      }
    }
  }

  function refreshOps() {
    opsGeneration += 1;
    opsFlight += 1;
    opsInFlight = false;
    if (opsTimer) window.clearTimeout(opsTimer);
    opsTimer = null;
    if (opsList) {
      opsList.replaceChildren();
      opsList.hidden = true;
    }
    if (opsStatus) {
      opsStatus.textContent = "Loading operations…";
      opsStatus.dataset.state = "loading";
    }
    if (opsVisible) void pollOps();
  }

  function setFollow(enabled) {
    follow = enabled;
    if (followButton) {
      followButton.setAttribute("aria-pressed", String(enabled));
      followButton.textContent = enabled ? "Following live" : "Follow live";
    }
  }

  function clearTimers() {
    if (castTimer) window.clearTimeout(castTimer);
    if (screenshotTimer) window.clearTimeout(screenshotTimer);
    castTimer = null;
    screenshotTimer = null;
  }

  function stopCast(target, notify = true) {
    clearTimers();
    castGeneration += 1;
    // Retire the generation's entries. Their responses may still arrive, but the generation guard
    // rejects them; keeping the network request alive also lets a caller observe a late response
    // without turning a normal target switch into a transport abort.
    castRequests.clear();
    screenshotRequests.clear();
    screenshotFallback = false;
    lastScreenshotAt = 0;
    if (notify && target) {
      void call("/api/panel/browser/cast/stop", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ target, session: selectedSession }),
        keepalive: true,
      }).catch(() => {});
    }
  }

  function clearFrame() {
    frame.removeAttribute("src");
    delete frame.dataset.target;
    delete frame.dataset.stream;
    frame.hidden = true;
    placeholder.hidden = false;
    placeholder.textContent = "Choose an open browser tab to view its live frame.";
    frameTime.textContent = "No frame received.";
  }

  function renderBrowserFrame(answer, target) {
    if (!browserVisible || retired || target !== selectedTarget || answer.target !== target) return false;
    if (typeof answer.data !== "string" || answer.data.length === 0
      || !/^[A-Za-z0-9+/]+={0,2}$/.test(answer.data)) return false;
    const stream = answer.stream === true;
    frame.src = `data:image/${stream ? "jpeg" : "png"};base64,${answer.data}`;
    frame.dataset.target = target;
    frame.dataset.stream = String(stream);
    frame.hidden = false;
    placeholder.hidden = true;
    const at = Number.isFinite(answer.at_ms) ? new Date(answer.at_ms) : null;
    const clock = at && !Number.isNaN(at.getTime()) ? at.toLocaleTimeString() : "time unavailable";
    frameTime.textContent = `Last frame ${clock} · ${stream ? "live cast" : "screenshot fallback"}`;
    return true;
  }

  function scheduleCast() {
    if (castTimer) window.clearTimeout(castTimer);
    castTimer = null;
    if (!browserVisible || retired || screenshotFallback || !selectedTarget || castRequests.has(castGeneration)) return;
    castTimer = window.setTimeout(() => {
      castTimer = null;
      void pollCast();
    }, CAST_POLL_MS);
  }

  async function pollCast() {
    if (!browserVisible || retired || screenshotFallback || !selectedTarget || castRequests.has(castGeneration)) return;
    const target = selectedTarget;
    const generation = castGeneration;
    const controller = new AbortController();
    const request = { controller };
    castRequests.set(generation, request);
    try {
      const query = new URLSearchParams({ target, session: selectedSession });
      const answer = await call(`/api/panel/browser/cast?${query}`, { signal: controller.signal });
      if (generation !== castGeneration || target !== selectedTarget) return;
      if (!renderBrowserFrame(answer, target)) throw new Error("cast frame unavailable");
      screenshotFallback = false;
    } catch {
      if (generation !== castGeneration || target !== selectedTarget || retired || browserStopped) return;
      screenshotFallback = true;
      if (castTimer) window.clearTimeout(castTimer);
      castTimer = null;
      browserStatus.textContent = "Screenshot fallback: live cast is unavailable; using lower-rate screenshots.";
      void call("/api/panel/browser/cast/stop", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ target, session: selectedSession }),
      }).catch(() => {});
      void pollScreenshot();
    } finally {
      if (castRequests.get(generation) === request) castRequests.delete(generation);
      if (generation === castGeneration) scheduleCast();
    }
  }

  function scheduleScreenshot() {
    if (screenshotTimer) window.clearTimeout(screenshotTimer);
    screenshotTimer = null;
    if (!browserVisible || retired || !screenshotFallback || !selectedTarget || screenshotRequests.has(castGeneration)) return;
    screenshotTimer = window.setTimeout(() => {
      screenshotTimer = null;
      void pollScreenshot();
    }, SCREENSHOT_POLL_MS);
  }

  async function pollScreenshot() {
    if (!browserVisible || retired || !screenshotFallback || !selectedTarget || screenshotRequests.has(castGeneration)) return;
    const target = selectedTarget;
    const generation = castGeneration;
    const controller = new AbortController();
    const request = { controller };
    screenshotRequests.set(generation, request);
    lastScreenshotAt = Date.now();
    try {
      const query = new URLSearchParams({ target, session: selectedSession });
      const answer = await call(`/api/panel/browser/screenshot?${query}`, { signal: controller.signal });
      if (generation !== castGeneration || target !== selectedTarget) return;
      if (!renderBrowserFrame(answer, target)) throw new Error("screenshot unavailable");
    } catch {
      if (generation === castGeneration && target === selectedTarget && !retired && !browserStopped) {
        browserStatus.textContent = "Screenshot fallback is temporarily unavailable.";
      }
    } finally {
      if (screenshotRequests.get(generation) === request) screenshotRequests.delete(generation);
      if (generation === castGeneration) scheduleScreenshot();
    }
  }

  function renderTargets(targets, preferred) {
    const previous = selectedTarget;
    browserTargets = Array.isArray(targets) ? targets.filter((target) => target && typeof target.id === "string" && target.id) : [];
    targetSelect.replaceChildren();
    for (const target of browserTargets) {
      const option = document.createElement("option");
      option.value = target.id;
      option.textContent = `${typeof target.title === "string" && target.title ? target.title : target.id} — ${typeof target.url === "string" && target.url ? target.url : "address unavailable"}`;
      targetSelect.append(option);
    }
    const next = browserTargets.some((target) => target.id === preferred) ? preferred
      : browserTargets.some((target) => target.id === previous) ? previous
        : browserTargets[0]?.id || "";
    if (next !== previous) stopCast(previous);
    selectedTarget = next;
    targetSelect.value = next;
    prefillAddress();
    if (!next) {
      stopCast(previous, false);
      clearFrame();
      return;
    }
    browserStopped = false;
    if (next !== previous) clearFrame();
    scheduleCast();
  }

  async function listTargets(preferred) {
    const generation = ++browserGeneration;
    try {
      const query = new URLSearchParams({ session: selectedSession });
      const answer = await call(`/api/panel/browser?${query}`, {}, BROWSER_LIST_TIMEOUT_MS);
      if (retired || !browserVisible || generation !== browserGeneration) return;
      renderTargets(answer.targets, preferred);
      browserStatus.textContent = !browserTargets.length ? "No open browser tabs."
        : screenshotFallback ? "Screenshot fallback is active." : "Browser targets listed.";
    } catch (error) {
      if (retired || !browserVisible || generation !== browserGeneration || browserStopped) return;
      // Machine codes are not product copy. Name the condition and one next step instead.
      const raw = String(error?.message || "");
      browserStatus.textContent = raw.includes("browser_stopped")
        ? "The browser is stopped. Open a tab to start it again."
        : raw.includes("not_installed") || raw.includes("browser_unavailable")
          ? "No managed browser pack is installed on this machine."
          : "The browser could not be reached. Try again in a moment.";
    }
  }

  function normalizedFilesPath(value) {
    if (typeof value !== "string" || value.includes("\0")) return null;
    if (value === "") return "";
    const parts = value.split("/");
    if (parts.some((part) => !part || part === "." || part === "..")) return null;
    return parts.join("/");
  }

  function filesUrl(path) {
    const normalized = normalizedFilesPath(path);
    return normalized === null ? null
      : normalized ? `/api/panel/files?path=${encodeURIComponent(normalized)}` : "/api/panel/files";
  }

  function validFilesEntry(entry) {
    return !!entry && typeof entry === "object"
      && typeof entry.name === "string" && entry.name.length > 0 && entry.name.length <= 1024
      && entry.name !== "." && entry.name !== ".." && !/[\0/]/.test(entry.name)
      && ["file", "directory", "other"].includes(entry.kind)
      && Number.isSafeInteger(entry.len) && entry.len >= 0;
  }

  function filesListing(answer, requestedPath) {
    const path = normalizedFilesPath(answer?.path);
    const expected = normalizedFilesPath(requestedPath);
    if (!answer || answer.root !== "workspace" || expected === null || path !== expected
      || answer.truncated !== false || !Array.isArray(answer.entries)
      || answer.entries.length > FILES_LIST_MAX_ENTRIES || !answer.entries.every(validFilesEntry)) return null;
    return { path, entries: answer.entries.map(({ name, kind, len }) => ({ name, kind, len })) };
  }

  function markFilesList() {
    if (!filesList || typeof filesList.scrollHeight !== "number" || typeof filesList.clientHeight !== "number") return;
    const fits = !!filesList.hidden || filesList.scrollHeight - filesList.clientHeight <= 1;
    const tabindex = fits ? null : "0";
    if (filesList.getAttribute("tabindex") !== tabindex) {
      if (tabindex === null) filesList.removeAttribute("tabindex");
      else filesList.setAttribute("tabindex", tabindex);
    }
  }

  function setFilesState(state, text) {
    if (!filesStatus) return;
    filesStatus.dataset.state = state;
    filesStatus.textContent = text;
    if (filesRetry) filesRetry.hidden = state !== "refused" && state !== "failed";
    if (filesList) filesList.hidden = state !== "success";
    markFilesList();
  }

  function renderFilesBreadcrumbs(path) {
    if (!filesBreadcrumbs) return;
    const parts = path ? path.split("/") : [];
    const labels = ["workspace", ...parts];
    const list = document.createElement("ol");
    list.className = "files-breadcrumb-list";
    labels.forEach((label, index) => {
      const target = parts.slice(0, index).join("/");
      const item = document.createElement("li");
      const button = document.createElement("button");
      button.type = "button";
      button.className = "files-breadcrumb";
      button.dataset.path = target;
      button.textContent = label;
      button.disabled = false;
      if (index === labels.length - 1) {
        button.disabled = true;
        // A breadcrumb names a location, never a page: the two route navs own the only page tokens.
        button.setAttribute("aria-current", "location");
      } else {
        button.addEventListener("click", () => {
          setFollow(false);
          void loadFiles(target);
        });
      }
      item.append(button);
      list.append(item);
    });
    filesBreadcrumbs.replaceChildren(list);
  }

  function filesLength(len) {
    return `${len} ${len === 1 ? "byte" : "bytes"}`;
  }

  function renderFilesRows(entries) {
    if (!filesList) return;
    filesList.replaceChildren();
    for (const entry of entries) {
      const row = document.createElement("li");
      row.className = "files-row";
      const name = document.createElement("span");
      name.className = "files-name";
      name.textContent = entry.name;
      const kind = document.createElement("span");
      kind.className = "files-kind";
      kind.textContent = entry.kind === "directory" ? "Directory"
        : entry.kind === "file" ? "File" : "Other";
      const length = document.createElement("span");
      length.className = "files-length";
      length.textContent = entry.kind === "file" ? filesLength(entry.len) : "—";
      const childPath = filesPath ? `${filesPath}/${entry.name}` : entry.name;
      if (entry.kind === "directory") {
        const button = document.createElement("button");
        button.type = "button";
        button.className = "files-directory";
        button.dataset.path = childPath;
        button.setAttribute("aria-label", `Open directory ${entry.name}`);
        button.addEventListener("click", () => {
          setFollow(false);
          void loadFiles(childPath);
        });
        button.append(name);
        row.append(button, kind, length);
      } else if (entry.kind === "file") {
        // A per-file action only for `file` rows; directories navigate and `other` rows are inert.
        const button = document.createElement("button");
        button.type = "button";
        button.id = "files-preview";
        button.className = "files-preview-button";
        button.dataset.path = childPath;
        button.setAttribute("aria-label", `Preview ${entry.name}`);
        button.textContent = "Preview";
        button.addEventListener("click", () => {
          setFollow(false);
          void loadPreview(childPath, button);
        });
        row.append(name, kind, length, button);
      } else {
        row.append(name, kind, length);
      }
      filesList.append(row);
    }
    markFilesList();
  }

  function renderFiles(listing) {
    // The path becomes a breadcrumb only after the device has confirmed this exact normalized listing.
    filesPath = listing.path;
    filesPendingPath = listing.path;
    if (filesPane) filesPane.dataset.path = listing.path;
    renderFilesBreadcrumbs(listing.path);
    renderFilesRows(listing.entries);
    if (!listing.entries.length) setFilesState("empty", "This directory is empty.");
    else setFilesState("success", `${listing.entries.length} ${listing.entries.length === 1 ? "entry" : "entries"} in this directory.`);
  }

  function focusFilesStatus() {
    const active = document.activeElement;
    if (active && active !== filesStatus && filesPane?.contains(active)) filesStatus.focus();
  }

  function filesPreviewUrl(path) {
    const normalized = normalizedFilesPath(path);
    return normalized ? `/api/panel/files/preview?path=${encodeURIComponent(normalized)}` : null;
  }

  // Only the bounded wire shape enters the pane. Text is assigned with textContent, never parsed.
  function validFilePreview(answer, requestedPath) {
    const path = normalizedFilesPath(answer?.path);
    const expected = normalizedFilesPath(requestedPath);
    if (!answer || answer.root !== "workspace" || expected === null || path !== expected
      || answer.encoding !== "utf8" || typeof answer.text !== "string"
      || !Number.isSafeInteger(answer.bytes) || answer.bytes < 0 || answer.bytes > FILES_PREVIEW_MAX_BYTES
      || typeof answer.truncated !== "boolean") return null;
    return { text: answer.text, truncated: answer.truncated };
  }

  function setFilesPreviewState(state, text) {
    if (!filesPreviewStatus) return;
    filesPreviewStatus.dataset.state = state;
    filesPreviewStatus.textContent = text;
  }

  // Invalidate on path change, tab change and pagehide: a retired answer can no longer repopulate.
  function invalidatePreview() {
    previewGeneration += 1;
    previewButton = null;
    lastGoodPreview = null;
    if (filesPreviewPane) filesPreviewPane.hidden = true;
    if (filesPreviewClose) filesPreviewClose.hidden = true;
    if (filesPreviewText) filesPreviewText.textContent = "";
    setFilesPreviewState("loading", FILES_PREVIEW_LOADING);
  }

  function closePreview() {
    const button = previewButton;
    invalidatePreview();
    button?.focus?.();
  }

  async function loadPreview(path, button) {
    if (retired || !filesVisible || !filesPreviewPane || !filesPreviewStatus || !filesPreviewText) return;
    previewButton = button ?? null;
    const generation = ++previewGeneration;
    setFilesPreviewState("loading", FILES_PREVIEW_LOADING);
    const url = filesPreviewUrl(path);
    if (!url) {
      setFilesPreviewState("failed", "Preview could not be loaded: the path is not a workspace file.");
      return;
    }
    try {
      const answer = await call(url, {}, WORKSPACE_TIMEOUT_MS);
      if (retired || !filesVisible || generation !== previewGeneration) return;
      const preview = validFilePreview(answer, path);
      if (!preview) {
        setFilesPreviewState("failed", "Preview could not be loaded: the device returned an invalid answer.");
        return;
      }
      lastGoodPreview = preview;
      filesPreviewText.textContent = preview.text;
      if (filesPreviewClose) filesPreviewClose.hidden = false;
      filesPreviewPane.hidden = false;
      // A truncated window is explicitly partial; it is never presented as the whole file.
      setFilesPreviewState("success", preview.truncated
        ? "Workspace preview ready — first 64 KiB only."
        : "Workspace preview ready.");
    } catch (error) {
      if (retired || !filesVisible || generation !== previewGeneration) return;
      const code = typeof error?.message === "string" ? error.message : "";
      const reason = Object.hasOwn(FILES_PREVIEW_REFUSALS, code) ? FILES_PREVIEW_REFUSALS[code] : null;
      const message = reason ? `Preview refused: ${reason}.`
        : "Preview could not be loaded. Check the machine connection, then retry.";
      // Refusals (notably not_text and too_large) keep the last good window on screen.
      if (reason && lastGoodPreview && filesPreviewPane && !filesPreviewPane.hidden) {
        filesPreviewText.textContent = lastGoodPreview.text;
        setFilesPreviewState("refused", message);
        return;
      }
      setFilesPreviewState("failed", message);
    }
  }

  async function loadFiles(requested = filesPath) {
    if (retired || !filesVisible || !filesStatus || !filesList) return;
    invalidatePreview();
    invalidateDiff();
    focusFilesStatus();
    const path = normalizedFilesPath(requested);
    const generation = ++filesGeneration;
    if (path !== null) filesPendingPath = path;
    filesList.replaceChildren();
    if (path === null) {
      setFilesState("failed", "Files could not be loaded: the device returned an invalid listing.");
      return;
    }
    setFilesState("loading", "Loading workspace files…");
    try {
      const answer = await call(filesUrl(path), {}, WORKSPACE_TIMEOUT_MS);
      if (retired || !filesVisible || generation !== filesGeneration) return;
      const listing = filesListing(answer, path);
      if (!listing) {
        setFilesState("failed", "Files could not be loaded: the device returned an invalid listing.");
        return;
      }
      renderFiles(listing);
    } catch (error) {
      if (retired || !filesVisible || generation !== filesGeneration) return;
      const code = typeof error?.message === "string" ? error.message : "";
      const refusal = Object.hasOwn(FILES_REFUSALS, code) ? FILES_REFUSALS[code] : null;
      if (refusal) setFilesState("refused", `Files refused: ${refusal}.`);
      else if (code === "files_unavailable") {
        setFilesState("failed", "Files could not be loaded: the workspace could not be read.");
      } else {
        setFilesState("failed", "Files could not be loaded. Check the machine connection, then retry.");
      }
    }
  }

  // The diff endpoint has its own documented vocabulary. Its refusals never echo the device's detail,
  // which may carry a host path or a raw byte dump. Each typed refusal has its own honest sentence.
  const FILES_DIFF_REFUSALS = Object.freeze({
    unauthorized: "panel authorization was not accepted",
    loopback_only: "this panel is available only on this machine",
    bad_query: "the request was malformed",
    bad_path: "the path must stay inside the workspace",
    outside_workspace: "the path resolves outside the workspace",
    not_found: "the workspace has no such file",
    no_baseline: "no baseline exists for this session in this boot",
    not_text: "the file is not UTF-8 text",
    files_unavailable: "the workspace could not be read",
  });
  const FILES_DIFF_LOADING = "Loading workspace diff…";
  const FILES_DIFF_KINDS = Object.freeze(["context", "added", "removed"]);

  function filesDiffUrl(path, session) {
    const normalized = normalizedFilesPath(path);
    const sid = typeof session === "string" && session ? session : "machine";
    return normalized ? `/api/panel/files/diff?path=${encodeURIComponent(normalized)}&session=${encodeURIComponent(sid)}` : null;
  }

  // Only the bounded wire shape enters the pane. Text is assigned with textContent, never parsed.
  function validFileDiff(answer, requestedPath, requestedSession) {
    if (!answer || answer.schema_version !== 1
      || normalizedFilesPath(answer.path) !== normalizedFilesPath(requestedPath)
      || answer.session !== requestedSession
      || (answer.baseline !== "available" && answer.baseline !== "none")
      || typeof answer.new_file !== "boolean" || typeof answer.truncated !== "boolean"
      || !Array.isArray(answer.lines)) return null;
    const lines = [];
    for (const line of answer.lines) {
      if (!line || !FILES_DIFF_KINDS.includes(line.kind) || typeof line.text !== "string") return null;
      lines.push({ kind: line.kind, text: line.text });
    }
    return { lines, truncated: answer.truncated };
  }

  function setFileDiffState(state, text) {
    if (!fileDiffStatus) return;
    fileDiffStatus.dataset.state = state;
    fileDiffStatus.textContent = text;
  }

  // Invalidate on path change, tab change, session change and pagehide: a retired answer can no
  // longer repopulate the pane, and the two panes can never disagree about the current session.
  function invalidateDiff() {
    diffGeneration += 1;
    diffButton = null;
    lastGoodDiff = null;
    if (fileDiffPane) fileDiffPane.hidden = true;
    if (fileDiffClose) fileDiffClose.hidden = true;
    if (fileDiffText) fileDiffText.textContent = "";
    setFileDiffState("loading", FILES_DIFF_LOADING);
  }

  function closeDiff() {
    const button = diffButton;
    invalidateDiff();
    button?.focus?.();
  }

  function paintDiff(diff) {
    if (!fileDiffText) return;
    const lines = diff.lines.map((line) => {
      const marker = line.kind === "added" ? "+ " : line.kind === "removed" ? "- " : "  ";
      return marker + line.text;
    });
    // Diff text is data, never markup: one textContent assignment keeps injected tags literal.
    fileDiffText.textContent = lines.join("\n");
  }

  async function fetchDiff(path, session) {
    if (retired || !filesVisible || !fileDiffPane || !fileDiffStatus || !fileDiffText) return;
    const generation = ++diffGeneration;
    setFileDiffState("loading", FILES_DIFF_LOADING);
    const url = filesDiffUrl(path, session);
    if (!url) {
      setFileDiffState("failed", "Diff could not be loaded: the path is not a workspace file.");
      return;
    }
    try {
      const answer = await call(url, {}, WORKSPACE_TIMEOUT_MS);
      if (retired || !filesVisible || generation !== diffGeneration) return;
      const diff = validFileDiff(answer, path, session);
      if (!diff) {
        setFileDiffState("failed", "Diff could not be loaded: the device returned an invalid answer.");
        return;
      }
      lastGoodDiff = diff;
      paintDiff(diff);
      if (fileDiffClose) fileDiffClose.hidden = false;
      fileDiffPane.hidden = false;
      // A truncated window is explicitly partial, never the whole change.
      setFileDiffState("success", diff.truncated
        ? "Workspace diff ready — first 200 diff lines only."
        : "Workspace diff ready.");
    } catch (error) {
      if (retired || !filesVisible || generation !== diffGeneration) return;
      const code = typeof error?.message === "string" ? error.message : "";
      const reason = Object.hasOwn(FILES_DIFF_REFUSALS, code) ? FILES_DIFF_REFUSALS[code] : null;
      const message = reason ? `Diff refused: ${reason}.`
        : "Diff could not be loaded. Check the machine connection, then retry.";
      // Typed refusals (notably no_baseline and not_text) keep the last good diff visible.
      if (lastGoodDiff && fileDiffPane && !fileDiffPane.hidden) {
        paintDiff(lastGoodDiff);
        setFileDiffState("refused", message);
        return;
      }
      setFileDiffState("failed", message);
    }
  }

  function showView(view) {
    if (retired || !["terminal", "browser", "files", "operations"].includes(view)) return;
    const previous = currentView;
    currentView = view;
    for (const tab of tabs) {
      const selected = tab.dataset.view === view;
      tab.setAttribute("aria-selected", String(selected));
      // Every tab stays in natural keyboard order; arrow keys still move between tabs.
      if (!tab.disabled) tab.tabIndex = 0;
    }
    if (terminalPane) terminalPane.hidden = view !== "terminal";
    if (browserPane) browserPane.hidden = view !== "browser";
    if (filesPane) filesPane.hidden = view !== "files";
    if (opsPane) opsPane.hidden = view !== "operations";
    markFilesList();
    browserVisible = view === "browser";
    filesVisible = view === "files";
    opsVisible = view === "operations";
    if (previous === "files" && view !== "files") filesGeneration += 1;
    if (previous !== view && (previous === "files" || view === "files")) {
      invalidatePreview();
      invalidateDiff();
    }
    if (previous === "operations" && view !== "operations") {
      opsGeneration += 1;
      opsFlight += 1;
      opsInFlight = false;
      if (opsTimer) window.clearTimeout(opsTimer);
      opsTimer = null;
    }
    if (previous === "browser" && view !== "browser") stopCast(selectedTarget);
    if (view === "terminal" && previous !== "terminal") {
      window.dispatchEvent(new Event("summrise:terminal-view"));
    }
    if (view === "browser" && previous !== "browser") void listTargets();
    if (view === "files" && previous !== "files") void loadFiles(filesPath);
    if (view === "operations" && previous !== "operations") void refreshOps();
  }

  function browserAction(path, body, success, refresh = true) {
    const run = async () => {
      if (retired) return false;
      // Ownership begins when this action actually starts, not when it is queued. A newer click must
      // not retire an older real request before the router has finished applying it.
      const generation = ++browserActionGeneration;
      browserStatus.textContent = "Working…";
      try {
        const answer = await call(path, {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify(body),
        });
        if (retired || generation !== browserActionGeneration) return false;
        browserStatus.textContent = success(answer);
        // Refresh is independent of the action queue: a hung list must never hold up Stop or Close.
        if (refresh) void listTargets(answer.target || selectedTarget);
        return true;
      } catch (error) {
        if (retired || generation !== browserActionGeneration) return false;
        browserStatus.textContent = `Browser action failed: ${error.message}`;
        return false;
      }
    };
    const result = browserActionQueue.then(run, run);
    browserActionQueue = result.catch(() => {});
    return result;
  }

  for (const tab of tabs) {
    if (tab.disabled) continue;
    tab.addEventListener("click", () => {
      setFollow(false);
      showView(tab.dataset.view);
    });
  }

  // Roving focus inside the live tablist: only the selected tab is a tab stop, and arrows move
  // focus and activate. Without this the four tabs add three extra stops to the keyboard path.
  byId("live-tabs")?.addEventListener("keydown", (event) => {
    const keys = ["ArrowLeft", "ArrowRight", "Home", "End"];
    if (!keys.includes(event.key)) return;
    const enabled = tabs.filter((tab) => !tab.disabled);
    if (!enabled.length) return;
    const at = Math.max(0, enabled.indexOf(document.activeElement));
    let next = at;
    if (event.key === "Home") next = 0;
    else if (event.key === "End") next = enabled.length - 1;
    else if (event.key === "ArrowRight") next = (at + 1) % enabled.length;
    else next = (at - 1 + enabled.length) % enabled.length;
    event.preventDefault();
    enabled[next]?.focus();
    if (enabled[next]) showView(enabled[next].dataset.view);
  });

  // One rail / one bottom tab bar: both list the same four destinations and both are real
  // navigations (no JS required). The key handler only adds roving focus within the owning nav.
  const viewLinks = [...document.querySelectorAll(".local-nav [data-machine-view], .local-tabbar [data-machine-view]")];
  for (const link of viewLinks) {
    link.addEventListener("keydown", (event) => {
      const keys = ["ArrowDown", "ArrowRight", "ArrowUp", "ArrowLeft", "Home", "End"];
      if (!keys.includes(event.key)) return;
      const owner = (node) => node.closest("nav");
      const side = viewLinks.filter((node) => owner(node) === owner(link));
      const at = side.indexOf(link);
      let next = at;
      if (event.key === "Home") next = 0;
      else if (event.key === "End") next = side.length - 1;
      else if (event.key === "ArrowDown" || event.key === "ArrowRight") next = (at + 1) % side.length;
      else next = (at - 1 + side.length) % side.length;
      event.preventDefault();
      side[next].focus();
    });
  }

  // Work master-detail on a phone: a row tap opens the detail as a bottom sheet with a back stop.
  // On desktop the same nodes stay side by side; no state is hidden from the DOM either way.
  const masterDetail = document.querySelector(".final-master-detail");
  const sheetBack = masterDetail?.querySelector(".sheet-back");
  const sheetDetail = masterDetail?.querySelector(".final-detail");
  const sheetMaster = masterDetail?.firstElementChild;
  let sheetTrigger = null;
  let triggerTabIndex = null;

  function closeSheet() {
    if (!masterDetail?.classList.contains("sheet-open")) return;
    masterDetail.classList.remove("sheet-open");
    sheetDetail?.removeAttribute("role");
    sheetDetail?.removeAttribute("aria-modal");
    sheetDetail?.removeAttribute("aria-label");
    if (sheetMaster) sheetMaster.removeAttribute("inert");
    // Focus returns to the row that opened the sheet, never to a hidden/detached node.
    if (sheetTrigger) {
      if (triggerTabIndex === null) sheetTrigger.removeAttribute("tabindex");
      sheetTrigger.focus();
      sheetTrigger = null;
      triggerTabIndex = null;
    }
  }

  masterDetail?.querySelector("#workspace-events")?.addEventListener("click", (event) => {
    if (window.innerWidth > 700) return;
    const row = event.target.closest(".workspace-event-row, .workspace-session-link");
    if (!row) return;
    sheetTrigger = row.closest("a[href], button, [tabindex]") || row;
    triggerTabIndex = sheetTrigger?.getAttribute("tabindex") ?? null;
    if (triggerTabIndex === null) sheetTrigger.tabIndex = -1;
    masterDetail.classList.add("sheet-open");
    if (sheetMaster) sheetMaster.setAttribute("inert", "");
    if (sheetDetail) {
      sheetDetail.setAttribute("role", "dialog");
      sheetDetail.setAttribute("aria-modal", "true");
      sheetDetail.setAttribute("aria-label", "Selected work");
    }
    sheetBack?.focus();
  });
  sheetBack?.addEventListener("click", closeSheet);
  // While the sheet is open the detail is the only live surface: Tab cycles inside it and Escape
  // closes it. `aria-modal` states that contract; the trap keeps the keyboard inside it too.
  function sheetFocusStops() {
    if (!sheetDetail) return [];
    return [...sheetDetail.querySelectorAll(
      'a[href], button:not([disabled]), input:not([disabled]):not([type="hidden"]), select:not([disabled]), textarea:not([disabled]), summary, [tabindex]:not([tabindex="-1"])'
    )].filter((node) => !node.hidden && node.getAttribute("aria-hidden") !== "true");
  }
  document.addEventListener("keydown", (event) => {
    if (!masterDetail?.classList.contains("sheet-open")) return;
    if (event.key === "Escape") {
      event.preventDefault();
      closeSheet();
      return;
    }
    if (event.key !== "Tab") return;
    const stops = sheetFocusStops();
    if (stops.length === 0) {
      event.preventDefault();
      sheetBack?.focus();
      return;
    }
    const first = stops[0];
    const last = stops[stops.length - 1];
    const active = document.activeElement;
    const inside = !!sheetDetail && sheetDetail.contains(active);
    if (event.shiftKey && (active === first || !inside)) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && (active === last || !inside)) {
      event.preventDefault();
      first.focus();
    }
  });

  // An in-page link can point at a node inside a collapsed <details>; open it before scrolling,
  // otherwise the browser scrolls to a hidden node and reveals nothing (Overview -> #updates).
  function openHashTarget() {
    const hash = window.location.hash.slice(1);
    if (!hash) return;
    let target = null;
    try { target = document.getElementById(decodeURIComponent(hash)); } catch (_) { return; }
    if (!target) return;
    const details = target.tagName === "DETAILS" ? target : target.closest("details");
    if (details) details.open = true;
    target.scrollIntoView?.({ block: "start" });
  }
  window.addEventListener("hashchange", openHashTarget);
  openHashTarget();

  // Attach session: the dropdown lists each live session with its opener; with no session the
  // control is disabled by the server, so there is no empty-state click to handle.
  byId("term-attach")?.addEventListener("click", () => {
    const select = byId("term-attach-select");
    const id = select?.value;
    if (!id) return;
    const url = new URL(window.location.href);
    url.searchParams.set("view", "live");
    url.searchParams.set("session", id);
    window.location.assign(url.toString());
  });

  sessionSelect?.addEventListener("change", () => {
    const next = sessionSelect.value || "machine";
    if (next === opsSession) return;
    opsSession = next;
    // A diff answered for the previous Selection must not paint after this session change.
    invalidateDiff();
    // A response already in flight belongs to the previous Selection. Retire it before starting a
    // fresh request; a hidden pane simply drops the old generation with no new poll.
    opsGeneration += 1;
    opsFlight += 1;
    opsInFlight = false;
    if (opsVisible) void refreshOps();
  });
  followButton?.addEventListener("click", () => {
    setFollow(!follow);
    if (follow && latestView) showView(latestView);
  });
  filesRetry?.addEventListener("click", () => {
    void loadFiles(filesPendingPath);
  });
  filesPreviewClose?.addEventListener("click", () => {
    closePreview();
  });
  fileDiffClose?.addEventListener("click", () => {
    closeDiff();
  });
  // The flat IA puts the Work write row and the Files trigger in separate views, so delegate from
  // the document: select by data-path and never by the shared id.
  document.addEventListener("click", (event) => {
    const button = event.target?.closest?.(".files-diff-button");
    if (!button) return;
    const path = button.dataset.path;
    if (!path) return;
    setFollow(false);
    diffButton = button;
    void fetchDiff(path, button.dataset.session || "machine");
  });
  targetSelect?.addEventListener("change", () => {
    selectTarget(targetSelect.value);
  });
  address?.addEventListener("input", markAddressEdited);
  address?.addEventListener("focus", focusAddress);
  address?.addEventListener("blur", blurAddress);
  byId("browser-open")?.addEventListener("click", () => {
    const url = address.value.trim();
    if (!url) {
      browserStatus.textContent = "Enter an address to open.";
      return;
    }
    void submitOpen(url);
  });
  byId("browser-navigate")?.addEventListener("click", () => {
    const url = address.value.trim();
    if (!selectedTarget) {
      browserStatus.textContent = "Choose a browser tab first.";
      return;
    }
    if (!url) {
      browserStatus.textContent = "Enter an address to navigate to.";
      return;
    }
    void submitNavigate(url);
  });
  byId("browser-close")?.addEventListener("click", () => {
    if (!selectedTarget) {
      browserStatus.textContent = "Choose a browser tab first.";
      return;
    }
    if (!window.confirm("Close this browser tab? The page will be closed.")) return;
    const closing = selectedTarget;
    void browserAction("/api/panel/browser/close", { target: closing, session: selectedSession }, () => {
      browserGeneration += 1;
      if (selectedTarget === closing) {
        stopCast(closing, false);
        selectedTarget = "";
        clearFrame();
      }
      return "Closed the selected tab.";
    });
  });
  byId("browser-stop")?.addEventListener("click", () => {
    if (!window.confirm("Stop the browser? All browser tabs will close.")) return;
    void browserAction("/api/panel/browser/stop", { session: selectedSession }, (answer) => {
      browserGeneration += 1;
      stopCast(selectedTarget, false);
      selectedTarget = "";
      browserTargets = [];
      browserStopped = true;
      clearFrame();
      targetSelect.replaceChildren();
      return answer.stopped ? "Browser stopped." : "Browser was not running.";
    }, false);
  });

  byId("session-end")?.addEventListener("click", async () => {
    const button = byId("session-end");
    const session = button?.dataset.session;
    if (!session || session === "machine" || button.disabled) return;
    if (!window.confirm("End this work session? The work record will be committed; Terminal and Browser resources stay open.")) return;
    button.disabled = true;
    try {
      await call(`/api/panel/session/${encodeURIComponent(session)}/end`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ session }),
      });
      window.location.reload();
    } catch (error) {
      button.disabled = false;
      setWorkspaceStatus(`Could not end work session: ${error.message}`, true);
    }
  });

  window.addEventListener("pagehide", () => {
    retired = true;
    workspaceGeneration += 1;
    filesGeneration += 1;
    invalidatePreview();
    invalidateDiff();
    opsGeneration += 1;
    opsFlight += 1;
    if (workspaceTimer) window.clearTimeout(workspaceTimer);
    if (opsTimer) window.clearTimeout(opsTimer);
    workspaceTimer = null;
    opsTimer = null;
    stopCast(selectedTarget);
  });

  markBoundedList();
  window.addEventListener("resize", markBoundedList);
  markFilesList();
  window.addEventListener("resize", markFilesList);
  // Capture phase: scroll does not bubble, and the first poll may create the list after load
  // (empty or unreadable pages start without one), so a listener bound to that initial list would
  // leave later lists without the end-of-list measurement. The section catches every list.
  activity.addEventListener("scroll", markBoundedList, true);

  // R10-422: exactly one current-page marker, owned by the nav the reader can actually see. The
  // server paints one on each route nav for no-JS clients; at runtime the desktop rail or the
  // visible phone app bar owns the single token. A CLOSED disclosure is not a rendered nav, so it
  // never claims the marker even though its links remain available once the menu is opened.
  const railNav = document.querySelector("aside.local-sidebar > nav.local-nav");
  const menuNav = document.querySelector("details.local-mobile-menu > nav.local-nav");
  const appBar = document.querySelector("nav.local-tabbar");
  const navSurfaces = [railNav, menuNav, appBar].filter(Boolean);
  const syncCurrentPage = () => {
    const narrow = window.matchMedia("(max-width: 700px)").matches;
    const owner = narrow ? appBar : railNav;
    // Timeline is a detail of Overview, so the current destination is Overview on that view.
    // Clear every surface first: a breakpoint change must leave exactly one marker, never two.
    const view = document.body?.dataset.machineView || "overview";
    const current = view === "work" ? "overview" : view;
    navSurfaces.forEach((nav) => {
      nav.querySelectorAll("a[data-machine-view]").forEach((link) => {
        link.removeAttribute("aria-current");
      });
    });
    if (!owner) return;
    const link = [...owner.querySelectorAll("a[data-machine-view]")]
      .find((candidate) => candidate.dataset.machineView === current);
    if (link) link.setAttribute("aria-current", "page");
  };
  syncCurrentPage();
  window.addEventListener("resize", syncCurrentPage);

  // The phone disclosure is a real sheet: Escape closes it and focus returns to its summary.
  const mobileMenu = document.querySelector("details.local-mobile-menu");
  const menuSummary = mobileMenu?.querySelector("summary");
  mobileMenu?.addEventListener("keydown", (event) => {
    if (event.key !== "Escape" || !mobileMenu.open) return;
    event.preventDefault();
    mobileMenu.open = false;
    menuSummary?.focus();
    syncCurrentPage();
  });
  mobileMenu?.addEventListener("toggle", syncCurrentPage);

  if (browserVisible) void listTargets();
  if (filesVisible) void loadFiles();
  if (opsVisible) void refreshOps();
  void pollWorkspace();
})();

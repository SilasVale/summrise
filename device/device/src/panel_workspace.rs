//! The device-local AI workspace projection: Session selection, bounded events and honest counts.

use maud::{html, Markup};

use crate::activity_contract::{
    self, AuditLineV1, SessionFactsV1, TimeFormatter, TxnFactV1, WorkspaceFactsV1, WorkspaceQueryV1,
};
use crate::panel;
use crate::panel::{PanelFacts, TxnFact};

/// The workspace feed's maximum event window.
pub(crate) const WORKSPACE_EVENTS: usize = 50;

/// One Session in the workspace selector, including transaction-only history.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct WorkspaceSession {
    pub(crate) id: String,
    pub(crate) kind: String,
    pub(crate) shell: String,
    pub(crate) holder: String,
    pub(crate) goal: Option<String>,
    pub(crate) goal_by: Option<String>,
    pub(crate) state: String,
    pub(crate) open_txn: Option<String>,
    pub(crate) open_purpose: Option<String>,
    pub(crate) last_call: Option<String>,
    pub(crate) last_call_at_ms: Option<u64>,
    pub(crate) alive: bool,
    pub(crate) started_at_ms: u64,
}

/// One AI operation in the workspace feed.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct WorkspaceEvent {
    pub(crate) id: u64,
    pub(crate) at_ms: u64,
    pub(crate) time: String,
    pub(crate) tool: String,
    pub(crate) group: String,
    pub(crate) summary: String,
    pub(crate) status: String,
    pub(crate) session: Option<String>,
    pub(crate) txn: Option<String>,
    pub(crate) args: String,
    pub(crate) outcome: String,
    pub(crate) source_boot: String,
    pub(crate) key: String,
}

/// Counts over the whole filtered workspace window, not only the returned page.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct WorkspaceCounts {
    pub(crate) calls: usize,
    pub(crate) failures: usize,
    pub(crate) refusals: usize,
}

/// The workspace projection shared by server rendering and the loopback JSON endpoint.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct WorkspaceView {
    pub(crate) schema_version: u32,
    pub(crate) selected_session: Option<String>,
    pub(crate) machine_work: bool,
    pub(crate) missing_session: bool,
    pub(crate) audit_unreadable: bool,
    pub(crate) sessions: Vec<WorkspaceSession>,
    pub(crate) events: Vec<WorkspaceEvent>,
    pub(crate) counts: WorkspaceCounts,
    pub(crate) truncated: bool,
}

/// Project the bounded audit tail into the selected Session or Machine work.
///
/// The token-bearing panel facts stop at this adapter. Selection, pairing, attribution, status,
/// summaries, filtering, counts and paging belong to the pure activity contract.
pub(crate) fn project(
    facts: &PanelFacts,
    requested: Option<&str>,
    limit: usize,
    source_boot: &str,
) -> WorkspaceView {
    let facts = workspace_facts(facts, source_boot, crate::update::now_ms());
    let query = WorkspaceQueryV1 {
        requested_session: requested.map(str::to_owned),
        limit,
    };
    let view = activity_contract::project(&facts, &query, &PanelTimeFormatter);

    WorkspaceView {
        schema_version: view.schema_version,
        selected_session: view.selected_session,
        machine_work: view.machine_work,
        missing_session: view.missing_session,
        audit_unreadable: view.audit_unreadable,
        sessions: view
            .sessions
            .into_iter()
            .map(|session| WorkspaceSession {
                id: session.id,
                kind: session.kind,
                shell: session.shell,
                holder: session.holder,
                goal: session.goal,
                goal_by: session.goal_by,
                state: session.state,
                open_txn: session.open_txn,
                open_purpose: session.open_purpose,
                last_call: session.last_call,
                last_call_at_ms: session.last_call_at_ms,
                alive: session.alive,
                started_at_ms: session.started_at_ms,
            })
            .collect(),
        events: view
            .events
            .into_iter()
            .map(|event| WorkspaceEvent {
                id: event.id,
                at_ms: event.at_ms,
                time: event.time,
                tool: event.tool,
                group: workspace_group(event.group),
                summary: event.summary,
                status: workspace_status(event.status),
                session: event.session,
                txn: event.txn,
                args: event.args,
                outcome: event.outcome,
                source_boot: event.source_boot,
                key: event.key,
            })
            .collect(),
        counts: WorkspaceCounts {
            calls: view.counts.calls,
            failures: view.counts.failures,
            refusals: view.counts.refusals,
        },
        truncated: view.truncated,
    }
}

/// Copy only the serializable facts the workspace contract consumes.
fn workspace_facts(facts: &PanelFacts, source_boot: &str, now_ms: u64) -> WorkspaceFactsV1 {
    WorkspaceFactsV1 {
        source_boot: source_boot.to_owned(),
        now_ms,
        sessions: facts
            .sessions
            .iter()
            .map(|live| SessionFactsV1 {
                kind: live.kind.clone(),
                shell: live.shell.clone(),
                id: live.id.clone(),
                holder: live.holder.clone(),
                goal: live.goal.clone(),
                goal_by: live.goal_by.clone(),
                open_txn: live.open_txn.clone(),
                open_purpose: live.open_purpose.clone(),
                last_call: live.last_call.clone(),
                last_call_at_ms: live.last_call_at_ms,
                alive: live.alive,
            })
            .collect(),
        txns: facts
            .txns
            .iter()
            .map(|txn| TxnFactV1 {
                id: txn.id.clone(),
                purpose: txn.purpose.clone(),
                author: txn.author.clone(),
                session: txn.session.clone(),
                work_session: txn.work_session.clone(),
                state: txn.state.clone(),
                reason: txn.reason.clone(),
                started_at_ms: txn.started_at_ms,
                ended_at_ms: txn.ended_at_ms,
                calls: txn.calls,
                failures: txn.failures,
                refusals: txn.refusals,
                duration_ms: txn.duration_ms,
                retained: txn.retained,
            })
            .collect(),
        audit: facts
            .audit
            .as_ref()
            .map(|audit| audit.iter().filter_map(workspace_audit_line).collect()),
        audit_truncated: facts.audit_truncated,
    }
}

fn workspace_audit_line(line: &serde_json::Value) -> Option<AuditLineV1> {
    let object = line.as_object()?;
    let text = |name| {
        object
            .get(name)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    };
    Some(AuditLineV1 {
        id: object.get("id").and_then(serde_json::Value::as_u64)?,
        ts_ms: object
            .get("ts_ms")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
        event: text("event")?,
        tool: text("tool"),
        decision: text("decision"),
        transport: text("transport"),
        args: text("args"),
        txn: text("txn"),
        ok: object.get("ok").and_then(serde_json::Value::as_bool),
        outcome: text("outcome"),
        error_kind: text("error_kind"),
        run_id: text("run_id"),
    })
}

struct PanelTimeFormatter;

impl TimeFormatter for PanelTimeFormatter {
    fn time(&self, at_ms: u64) -> Option<String> {
        panel::local_at(at_ms).map(|at| at.format("%H:%M:%S").to_string())
    }

    fn date_time(&self, at_ms: u64) -> Option<String> {
        panel::local_at(at_ms).map(|at| at.format("%Y-%m-%d %H:%M:%S").to_string())
    }
}

fn workspace_group(group: activity_contract::ResourceGroup) -> String {
    match group {
        activity_contract::ResourceGroup::Terminal => "terminal",
        activity_contract::ResourceGroup::Browser => "browser",
        activity_contract::ResourceGroup::Files => "files",
        activity_contract::ResourceGroup::Runs => "runs",
        activity_contract::ResourceGroup::Other => "other",
    }
    .to_owned()
}

fn workspace_status(status: activity_contract::CallStatus) -> String {
    match status {
        activity_contract::CallStatus::Running => "running",
        activity_contract::CallStatus::Ok => "ok",
        activity_contract::CallStatus::Failed => "failed",
        activity_contract::CallStatus::Refused => "refused",
        activity_contract::CallStatus::Unknown => "unknown",
    }
    .to_owned()
}

fn event_status_label(status: &str) -> &'static str {
    match status {
        "running" => "Working",
        "ok" => "Done",
        "failed" => "Failed",
        "refused" => "Refused",
        _ => "Unknown",
    }
}

/// The one renderer switch: a recorded tool collapsed into the closed 10-value `ui_card` set
/// (AI Ops UI §11.3). This is a presentation hint derived from an already-recorded tool name; it
/// never invents a second event union or a new field on the canonical projection.
pub(crate) fn ui_card(tool: &str) -> &'static str {
    if tool.starts_with("browser.") {
        "browser"
    } else if tool.starts_with("terminal.") {
        "terminal"
    } else if tool.starts_with("files.") {
        "file_op"
    } else if tool.starts_with("runs.") {
        "release_ci"
    } else if tool.contains("screenshot") || tool.contains("capture") {
        "screenshot"
    } else if tool.contains("decision") || tool.contains("approval") {
        "approval"
    } else if tool.contains("screen") {
        "screen_op"
    } else if tool.contains("diff") {
        "file_diff"
    } else {
        "agent_step"
    }
}

/// The closed empty-key set from AI Ops UI §6: exactly seven keys, each one hairline glyph, one
/// sentence (≤2 lines) and one action. No eighth key, no decorative grey dot, no near-synonym.
pub(crate) const EMPTY_STATE_KEYS: [&str; 7] = ["E1", "E2", "E3", "E4", "E5", "E6", "E7"];

pub(crate) fn empty_state_copy(key: &str) -> &'static str {
    match key {
        "E1" => "No call has been recorded on this machine yet.",
        "E2" => "Only steps the machine reported itself. No calls through the console were recorded in this window.",
        "E3" => "The activity record could not be read. Nothing is shown until it is available.",
        "E4" => "Showing newest 200 records · older not retained",
        "E5" => "No steps match these filters.",
        "E6" => "No managed Chrome pack on this machine. Install the pack to see a live viewport.",
        "E7" => "No live session on this machine. Open a pty or serial session to start.",
        _ => "No call has been recorded on this machine yet.",
    }
}

pub(crate) fn empty_state_action(key: &str) -> &'static str {
    match key {
        "E1" => "Open Activity",
        "E2" => "Show reported only",
        "E3" => "Retry",
        "E4" => "Open full audit",
        "E5" => "Clear filters",
        "E6" => "How to install",
        "E7" => "New session",
        _ => "Open Activity",
    }
}

/// One empty state as markup. `data-empty-key` makes the closed set machine-checkable in the
/// rendered gate; the copy and its single action come only from the two tables above.
pub(crate) fn empty_state(key: &str, href: &str) -> Markup {
    debug_assert!(
        EMPTY_STATE_KEYS.contains(&key),
        "the empty key must be one of E1–E7"
    );
    html! {
        div class="ops-empty" data-empty-key=(key) role="status" {
            p { (empty_state_copy(key)) }
            a class="final-btn" href=(href) { (empty_state_action(key)) }
        }
    }
}

/// The normalized relative path a `files.write` row worked on, lifted only from that row's
/// recorded `path=` argument. A row with no path gets **no** diff control rather than a button that
/// would ask the endpoint for the workspace root. Only normal components survive, joined with `/`
/// on every host — the same normalization the Files API echoes, so the button names exactly the key
/// the loopback diff endpoint expects.
pub(crate) fn diff_path_from_args(args: &str) -> Option<String> {
    let raw = args
        .split_whitespace()
        .find_map(|part| part.strip_prefix("path="))?;
    let normalized = std::path::Path::new(raw)
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(part) => part.to_str(),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/");
    (!normalized.is_empty()).then_some(normalized)
}

/// The Session an audit row worked on, from its transaction or a Terminal argument.
///
/// Transaction declarations never stand in for an operation. A transaction id resolves only
/// through the supplied facts; Browser and Files calls therefore keep their recorded Session
/// without guessing from command text. Only Terminal tools may fall back to `session=<id>`.
pub(crate) fn session_for_row(line: &serde_json::Value, txns: &[TxnFact]) -> Option<String> {
    activity_contract::session_for_row(line, txns)
}

impl activity_contract::SessionAttributionLine for serde_json::Value {
    fn tool(&self) -> Option<&str> {
        self.get("tool").and_then(serde_json::Value::as_str)
    }

    fn txn(&self) -> Option<&str> {
        self.get("txn").and_then(serde_json::Value::as_str)
    }

    fn args(&self) -> Option<&str> {
        self.get("args").and_then(serde_json::Value::as_str)
    }
}

impl activity_contract::SessionAttributionTxn for TxnFact {
    fn id(&self) -> &str {
        &self.id
    }

    fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    fn work_session(&self) -> Option<&str> {
        self.work_session.as_deref()
    }
}

/// The workspace shell's component rules. Palette, type, spacing and focus remain the shared product
/// tokens; this sheet only gives the activity/live split and the collapsed machine controls shape.
pub(crate) const WORKSPACE_COMPONENTS: &str = r##"
  .workspace-shell { display:grid; gap:var(--sp-5); min-width:0; }
  .workspace-hero .actions { margin-left:auto; }
  .workspace-layout { display:grid; grid-template-columns:minmax(20rem, 1fr) minmax(0, 1.55fr); gap:var(--sp-5); align-items:start; min-width:0; }
  .workspace-activity, .workspace-live { min-width:0; border:1px solid var(--line); border-radius:var(--radius); background:var(--panel); }
  .workspace-pane-head { display:flex; flex-wrap:wrap; align-items:center; gap:var(--sp-2) var(--sp-3); padding:var(--sp-4); border-bottom:1px solid var(--line); }
  .workspace-pane-head h2 { margin:0; font-size:var(--fs-lg); font-weight:var(--fw-semi); }
  .workspace-pane-head .hint { margin-left:auto; }
  .workspace-session-bar { display:grid; gap:var(--sp-3); padding:var(--sp-4); border-bottom:1px solid var(--line); }
  .workspace-session-form { display:grid; grid-template-columns:minmax(0, 1fr) auto; gap:var(--sp-2); margin:0; padding:0; border:0; }
  .workspace-session-form label { grid-column:1 / -1; }
  .workspace-session-form select { min-width:0; min-height:var(--control-h); font:inherit; font-size:var(--fs-base); color:var(--ink); background:var(--surface); border:1px solid var(--line-strong); border-radius:var(--radius-sm2); padding:0 var(--sp-2); }
  .workspace-session-form button { min-height:var(--control-h); font:inherit; font-size:var(--fs-base); font-weight:var(--fw-semi); padding:var(--sp-2) var(--sp-3); border:1px solid transparent; border-radius:var(--radius-sm2); background:var(--accent-solid); color:var(--accent-fg); cursor:pointer; }
  .workspace-session-links { display:flex; flex-wrap:wrap; gap:var(--sp-2); }
  .workspace-session-link { max-width:100%; padding:var(--sp-1) var(--sp-2); border:1px solid var(--line); border-radius:var(--radius-pill); color:var(--muted); font-size:var(--fs-base); text-decoration:none; overflow-wrap:anywhere; }
  .workspace-session-link[aria-current="page"], .workspace-session-link[data-active-session="true"] { border-color:var(--accent); color:var(--accent); }
  .workspace-session-summary { display:grid; gap:var(--sp-2); margin:0; padding:var(--sp-4); border-bottom:1px solid var(--line); }
  .workspace-session-summary h3 { margin:0; font-size:var(--fs-base); font-weight:var(--fw-semi); overflow-wrap:anywhere; }
  .workspace-session-summary p { margin:0; }
   /* Ending work is destructive: danger tone by default, never only on hover. */
   #session-end { min-height:var(--control-h); font:inherit; font-size:var(--fs-base); font-weight:var(--fw-semi); padding:var(--sp-2) var(--sp-3); border:1px solid var(--danger); border-radius:var(--radius-sm2); background:var(--danger-soft); color:var(--danger); cursor:pointer; }
   #session-end:disabled { color:var(--disabled-fg); background:var(--disabled-bg); border-color:var(--line); cursor:not-allowed; }
  .workspace-goal { font-family:var(--font-serif); }
  .workspace-counts { display:flex; flex-wrap:wrap; align-items:center; gap:var(--sp-1) var(--sp-2); margin:0; padding:var(--sp-3) var(--sp-4); border-bottom:1px solid var(--line); }
  .workspace-counts .chip { color:var(--muted); }
  .workspace-counts .chip.ok { color:var(--ok); }
  .workspace-counts .chip.fail { color:var(--danger); }
  .workspace-counts-caption { color:var(--faint); font-size:var(--fs-sm); }
  .workspace-event-list {
    list-style:none; max-height:36rem; margin:0; padding:0; overflow:auto;
    scrollbar-width:thin; scrollbar-color:var(--line-strong) transparent;
  }
  .workspace-event-list::-webkit-scrollbar { width: var(--sp-2-5); }
  .workspace-event-list::-webkit-scrollbar-track { background: transparent; }
  .workspace-event-list::-webkit-scrollbar-thumb { background: var(--line-strong); border-radius: var(--radius-pill); }
  /* The bounded list scrolls, but Chrome's overlay scrollbars draw nothing at rest, so the row cut at
     the card edge read as broken. The wrapper paints a bottom fade only while the live layer measures
     more activity below (`data-scrollable`), and clears it at the end of the list; the fade is a
     pointer-events-free overlay on the wrapper, never a background on a text ancestor, so the
     accessibility contract can still measure every row's contrast. The thin painted scrollbar is the
     pointer-user equivalent.
     THE SAME MEASUREMENT OPENS THE CLIPPED WINDOW TO THE KEYBOARD. The list is the scroll container, so
     the live layer gives it `tabindex="0"` exactly while `scrollHeight > clientHeight` — a list that
     already shows every row is not an interactive region and adds no Tab stop, and below 900px
     (max-height:none) the measurement sees no clip at all. The page's universal `:focus-visible` ring
     (2px solid accent, 2px offset) is deliberately not overridden here, so the focused region keeps
     the same visible outline every other control uses. */
  .workspace-event-scroll { position:relative; min-width:0; }
  .workspace-event-scroll::after { content:""; position:absolute; left:0; right:var(--sp-2-5); bottom:0; height:2.5rem; background:linear-gradient(transparent, var(--panel)); opacity:0; pointer-events:none; transition:opacity var(--dur-interaction); }
  .workspace-event-scroll[data-scrollable="true"]::after { opacity:1; }
  .workspace-event { display:grid; grid-template-columns:auto minmax(0, 1fr) auto; gap:var(--sp-1) var(--sp-3); align-items:baseline; padding:var(--sp-3) var(--sp-4); border-bottom:1px solid var(--line); min-width:0; }
  .workspace-event:last-child { border-bottom:0; }
  .workspace-event-time { color:var(--muted); font-family:var(--font-mono); font-size:var(--fs-sm); }
  .workspace-event-summary { min-width:0; font-size:var(--fs-base); overflow-wrap:anywhere; }
  .workspace-event-group { color:var(--faint); font-size:var(--fs-base); text-transform:uppercase; letter-spacing:var(--tracking-label); }
  .workspace-event-evidence { grid-column:2 / -1; min-width:0; }
  .workspace-event-evidence summary { cursor:pointer; color:var(--muted); font-size:var(--fs-base); }
  .workspace-event-evidence dl { margin-top:var(--sp-2); }
  .workspace-event-evidence dd { white-space:pre-wrap; }
  .workspace-note { margin:0; padding:var(--sp-3) var(--sp-4); color:var(--muted); font-size:var(--fs-base); line-height:1.6; border-top:1px solid var(--line); }
  /* The follow toggle carries its own state: a green dot and "Following live" while pressed, so the
     state is readable without hovering. The dot is a pseudo-element, leaving textContent to JS. */
  #follow-current { margin-left:auto; min-height:var(--control-h); font:inherit; font-size:var(--fs-base); font-weight:var(--fw-semi); padding:var(--sp-2) var(--sp-3); border:1px solid var(--line-strong); border-radius:var(--radius-sm2); background:var(--surface); color:var(--ink); cursor:pointer; }
  #follow-current[aria-pressed="true"]::before { content:""; display:inline-block; width:var(--sp-2); height:var(--sp-2); margin-right:var(--sp-2); border-radius:var(--radius-pill); background:var(--ok); vertical-align:middle; }
  /* Live status only speaks when it is not the default: an idle status stays in the accessibility
     tree but out of sight, so the header shows one state concept instead of two competing badges. */
  .workspace-status-chip.is-idle { position:absolute; width:1px; height:1px; margin:-1px; padding:0; overflow:hidden; clip-path:inset(50%); white-space:nowrap; }
  /* Segmented control: one recessed track, one raised selected cell with an accent indicator. */
  #live-tabs { display:flex; flex-wrap:wrap; gap:var(--sp-1); padding:var(--sp-1); border-bottom:1px solid var(--line); background:var(--panel-2); border-radius:var(--radius-sm2); }
  .live-tab { display:inline-flex; flex-wrap:wrap; align-items:baseline; gap:var(--sp-2); min-height:var(--control-h); padding:var(--sp-2) var(--sp-3); border:1px solid transparent; border-radius:var(--radius-sm2); background:transparent; color:var(--muted); font:inherit; font-size:var(--fs-base); font-weight:var(--fw-semi); cursor:pointer; }
  .live-tab[aria-selected="true"] { background:var(--panel); color:var(--accent); border-color:var(--line); box-shadow:var(--elev-segment), inset 0 -2px 0 var(--accent); }
  .live-tab:disabled { color:var(--faint); background:transparent; border-style:dashed; cursor:not-allowed; }
  .live-tab-stage { font-size:var(--fs-base); font-weight:500; }
  .workspace-view-pane { min-width:0; padding:var(--sp-4); }
  .workspace-view-pane[hidden] { display:none; }
  .workspace-disabled { display:grid; place-items:center; min-height:20rem; margin:0; color:var(--muted); text-align:center; line-height:1.6; }
  .browser-controls { display:grid; gap:var(--sp-3); min-width:0; }
  .browser-controls label { font-size:var(--fs-base); font-weight:600; }
  #browser-targets, #browser-address { width:100%; min-width:0; min-height:var(--control-h); font:inherit; font-size:var(--fs-base); color:var(--ink); background:var(--surface); border:1px solid var(--line-strong); border-radius:var(--radius-xs); padding:var(--sp-2) var(--sp-3); }
  .browser-address-row { display:grid; grid-template-columns:minmax(0, 1fr) auto; gap:var(--sp-2); align-items:end; }
  .browser-address-row label { grid-column:1 / -1; }
  .browser-address-hint { position:absolute; width:1px; height:1px; margin:-1px; padding:0; border:0; overflow:hidden; clip-path:inset(50%); white-space:nowrap; }
  .browser-actions { display:flex; flex-wrap:wrap; gap:var(--sp-2); }
  .browser-actions button { flex:1 1 8rem; min-height:var(--control-h); font:inherit; font-size:var(--fs-base); font-weight:600; padding:var(--sp-2) var(--sp-3); border:1px solid var(--line-strong); border-radius:var(--radius-xs); background:var(--surface); color:var(--ink); cursor:pointer; }
  /* One primary in the row: Navigate commits the address; Close/Stop stay neutral so the row reads
     in the order it acts instead of as three equal-weight buttons. */
  #browser-navigate { background:var(--accent-solid); color:var(--accent-fg); border-color:transparent; }
  #browser-navigate:hover { background:var(--accent-hover); color:var(--accent-fg); }
  #browser-operation { margin:var(--sp-3) 0 0; font-size:var(--fs-base); font-weight:var(--fw-semi); overflow-wrap:anywhere; }
  .browser-stage { min-width:0; margin-top:var(--sp-3); }
  #browser-frame { display:block; width:100%; max-width:100%; min-height:16rem; max-height:32rem; object-fit:contain; border:1px solid var(--line-strong); border-radius:var(--radius-xs); background:var(--term-canvas); }
  #browser-frame[hidden] { display:none; }
  #browser-placeholder { min-height:16rem; border:1px dashed var(--line-strong); border-radius:var(--radius-xs); }
  #browser-status, #browser-frame-time { margin:var(--sp-3) 0 0; overflow-wrap:anywhere; }
  .files-breadcrumbs, .files-list { min-width:0; }
  .files-breadcrumb-list { display:flex; flex-wrap:wrap; gap:var(--sp-1) var(--sp-2); list-style:none; margin:0 0 var(--sp-3); padding:0; }
  .files-breadcrumb-list li { min-width:0; }
  .files-breadcrumb-list li + li::before { content:"/"; margin-right:var(--sp-2); color:var(--faint); }
  .files-breadcrumb { min-height:var(--control-h); max-width:100%; padding:var(--sp-2) var(--sp-3); border:1px solid var(--line-strong); border-radius:var(--radius-xs); background:var(--surface); color:var(--accent); font:inherit; font-size:var(--fs-base); font-weight:600; overflow-wrap:anywhere; cursor:pointer; }
  .files-breadcrumb:disabled { color:var(--ink); cursor:default; }
  .files-status { margin:0 0 var(--sp-3); color:var(--muted); font-size:var(--fs-base); font-weight:var(--fw-semi); overflow-wrap:anywhere; }
  .files-status[data-state="refused"], .files-status[data-state="failed"] { color:var(--error); }
  #files-retry { min-height:var(--control-h); margin-bottom:var(--sp-3); padding:var(--sp-2) var(--sp-3); border:1px solid transparent; border-radius:var(--radius-xs); background:var(--accent-solid); color:var(--accent-fg); font:inherit; font-size:var(--fs-base); font-weight:600; cursor:pointer; }
  #files-retry[hidden], #files-list[hidden] { display:none; }
  .files-list { list-style:none; max-height:36rem; margin:0; padding:0; overflow:auto; border:1px solid var(--line-strong); border-radius:var(--radius-xs); scrollbar-width:thin; scrollbar-color:var(--line-strong) transparent; }
  .files-row { display:grid; grid-template-columns:minmax(0, 1fr) auto auto auto; gap:var(--sp-1) var(--sp-3); align-items:center; min-width:0; padding:var(--sp-3) var(--sp-4); border-bottom:1px solid var(--line); font-size:var(--fs-base); }
  .files-row:last-child { border-bottom:0; }
  .files-name, .files-kind, .files-length { min-width:0; }
  .files-name { overflow-wrap:anywhere; }
  .files-kind, .files-length { color:var(--muted); font-size:var(--fs-base); white-space:nowrap; }
  .files-directory, .files-preview-button, .files-diff-button { width:100%; min-height:var(--control-h); padding:var(--sp-2) var(--sp-3); border:1px solid var(--line); border-radius:var(--radius-xs); background:var(--surface); color:var(--accent); font:inherit; font-size:var(--fs-base); font-weight:600; text-align:left; overflow-wrap:anywhere; cursor:pointer; }
  .files-preview-button, .files-diff-button { box-sizing:border-box; width:auto; max-width:100%; white-space:nowrap; }
  /* The preview and diff regions are bounded, independently scrollable windows. Every box is
     min-width:0 and long lines wrap, so neither content nor a diff can create horizontal overflow
     at 390/1280/1440. Both panes share this one no-overflow rule set and the same box model. */
  .files-preview, .files-diff { min-width:0; margin-top:var(--sp-4); }
  .files-preview[hidden], .files-diff[hidden] { display:none; }
  .files-preview-status { margin:0 0 var(--sp-2); color:var(--muted); font-size:var(--fs-base); font-weight:var(--fw-semi); overflow-wrap:anywhere; }
  .files-preview-status[data-state="refused"], .files-preview-status[data-state="failed"] { color:var(--error); }
  .files-preview-close { box-sizing:border-box; min-height:var(--control-h); margin:0 0 var(--sp-2); padding:var(--sp-2) var(--sp-3); border:1px solid var(--line-strong); border-radius:var(--radius-xs); background:var(--surface); color:var(--ink); font:inherit; font-size:var(--fs-base); font-weight:600; cursor:pointer; }
  .files-preview-close[hidden] { display:none; }
  .files-preview-text { box-sizing:border-box; display:block; min-width:0; width:100%; max-width:100%; max-height:24rem; margin:0; padding:var(--sp-3); overflow:auto; white-space:pre-wrap; overflow-wrap:anywhere; border:1px solid var(--line-strong); border-radius:var(--radius-xs); background:var(--term-canvas); color:var(--ink); font-family:var(--font-mono); font-size:var(--fs-base); scrollbar-width:thin; scrollbar-color:var(--line-strong) transparent; }
  .files-diff-status { margin:0 0 var(--sp-2); color:var(--muted); font-size:var(--fs-base); font-weight:var(--fw-semi); overflow-wrap:anywhere; }
  .files-diff-status[data-state="refused"], .files-diff-status[data-state="failed"] { color:var(--error); }
  .files-diff-close { box-sizing:border-box; min-height:var(--control-h); margin:0 0 var(--sp-2); padding:var(--sp-2) var(--sp-3); border:1px solid var(--line-strong); border-radius:var(--radius-xs); background:var(--surface); color:var(--ink); font:inherit; font-size:var(--fs-base); font-weight:600; cursor:pointer; }
  .files-diff-close[hidden] { display:none; }
  .files-diff-text { box-sizing:border-box; display:block; min-width:0; width:100%; max-width:100%; max-height:24rem; margin:0; padding:var(--sp-3); overflow:auto; white-space:pre-wrap; overflow-wrap:anywhere; border:1px solid var(--line-strong); border-radius:var(--radius-xs); background:var(--term-canvas); color:var(--ink); font-family:var(--font-mono); font-size:var(--fs-base); scrollbar-width:thin; scrollbar-color:var(--line-strong) transparent; }
  .ops-status { margin:0 0 var(--sp-3); color:var(--muted); font-size:var(--fs-base); font-weight:var(--fw-semi); overflow-wrap:anywhere; }
  .ops-status[data-state="missing"], .ops-status[data-state="failed"] { color:var(--error); }
  .ops-list { list-style:none; max-height:36rem; margin:0; padding:0; overflow:auto; border:1px solid var(--line-strong); border-radius:var(--radius-xs); scrollbar-width:thin; scrollbar-color:var(--line-strong) transparent; }
  .ops-list[hidden] { display:none; }
  .ops-row { display:grid; grid-template-columns:auto minmax(0, 1fr) auto; gap:var(--sp-1) var(--sp-3); align-items:baseline; min-width:0; padding:var(--sp-3) var(--sp-4); border-bottom:1px solid var(--line); font-size:var(--fs-base); }
  .ops-row:last-child { border-bottom:0; }
  .ops-time { color:var(--muted); font-family:var(--font-mono); font-size:var(--fs-sm); }
  .ops-summary { min-width:0; overflow-wrap:anywhere; }
  .ops-group { margin-right:var(--sp-2); color:var(--faint); font-size:var(--fs-base); text-transform:uppercase; letter-spacing:var(--tracking-label); }
   .machine-details { min-width:0; border:1px solid var(--line); border-radius:var(--radius); background:var(--panel); }
  .machine-details > summary { min-height:var(--control-h); padding:var(--sp-3) var(--sp-4); font-size:var(--fs-base); font-weight:var(--fw-semi); color:var(--ink); cursor:pointer; }
  /* The summary's label and its section hints are two items, not one word. They stay inline and the
     gap is the hint's own margin, so the native list-item marker always shares the first line with
     the label: a block or flex wrapper would be full-width at 390px and orphan the marker above it
     (the summary would grow to three lines). The summary itself stays list-item, so it is still a
     native disclosure. */
  .machine-details > summary > .hint { margin-left:var(--sp-3); }
  .machine-details[open] > summary { border-bottom:1px solid var(--line); }
  .machine-details-body { display:grid; gap:var(--sp-5); padding:var(--sp-4); }
  .machine-detail-section { min-width:0; }
  .machine-detail-section > h3 { margin:0 0 var(--sp-3); font-size:var(--fs-base); font-weight:var(--fw-semi); }
  .machine-detail-grid { display:grid; grid-template-columns:repeat(2, minmax(0, 1fr)); gap:var(--sp-5); }
  .machine-copy-tools { display:flex; flex-wrap:wrap; align-items:center; gap:var(--sp-2); margin-bottom:var(--sp-4); }
  .term-panel-body { display:grid; gap:var(--sp-3); min-width:0; }
  .term-panel-heading { display:flex; flex-wrap:wrap; align-items:baseline; gap:var(--sp-2) var(--sp-3); }
  .term-panel-heading h3 { margin:0; font-size:var(--fs-base); font-weight:var(--fw-semi); }
  .term-panel-heading .hint { margin:0; }
  .term-serial-details { min-width:0; }
  .term-serial-details > summary { min-height:var(--control-h); padding:var(--sp-2) 0; color:var(--muted); font-size:var(--fs-base); cursor:pointer; }
  .term-serial-fields { display:flex; flex-wrap:wrap; align-items:end; gap:var(--sp-2); padding:var(--sp-2) 0 var(--sp-3); }
  .term-sessions { margin:0; padding-top:var(--sp-3); border-top:1px solid var(--line); }
  .term-session-list { display:flex; flex-wrap:wrap; gap:var(--sp-2); list-style:none; margin:var(--sp-2) 0 0; padding:0; }
  .term-session-link { max-width:100%; overflow-wrap:anywhere; }
  @media (max-width: 900px) {
    .workspace-layout, .machine-detail-grid { grid-template-columns:minmax(0, 1fr); }
    /* Reading order is DOM order: the AI activity summary stays above Live view. */
    .workspace-event-list { max-height:none; }
    .workspace-event { grid-template-columns:minmax(0, 1fr) auto; }
    .workspace-event-time { grid-column:1; }
    .workspace-event-summary { grid-column:1 / -1; }
    .workspace-event > .chip { grid-column:2; grid-row:1; justify-self:end; }
    .workspace-event-evidence { grid-column:1 / -1; }
  }
  @media (max-width: 600px) {
    .workspace-hero .actions { margin-left:0; width:100%; }
    .workspace-event { grid-template-columns:auto minmax(0, 1fr); }
    .workspace-event > .chip { grid-column:2; justify-self:start; }
    .workspace-event-evidence { grid-column:1 / -1; }
    .workspace-session-form { grid-template-columns:minmax(0, 1fr); }
    .workspace-pane-head .hint { margin-left:0; }
    #follow-current { margin-left:0; }
    .ops-row { grid-template-columns:auto minmax(0, 1fr); }
    .ops-row > .chip { grid-column:2; justify-self:start; }
    /* Two columns, not a ragged wrap: Terminal/Browser share row one and Files/Operations row two,
       so the narrow tablist reads as a deliberate 2-row control at every width. */
    #live-tabs { display:grid; grid-template-columns:repeat(2, minmax(0, 1fr)); }
    .live-tab { justify-content:center; }
    .browser-address-row { grid-template-columns:minmax(0, 1fr); }
    .browser-address-row button { width:100%; }
    .term-close { margin-left:0; }
  }
"##;

/// The explicitly selected Session id, even when its Terminal is closed, stale or not yet known.
/// An explicit id must reach the browser so it can report that fact instead of attaching another
/// Session. With no explicit id, the projection's default selection still reaches the Terminal pane.
pub(crate) fn terminal_session(view: &WorkspaceView, requested: Option<&str>) -> Option<String> {
    // A work id names a recorded stream, not a terminal, so it never reaches a terminal pane. An
    // explicit non-work id still reaches it even when unknown, so the browser can report "missing
    // session" instead of attaching a different one. The projection's implicit fallback is kept
    // only when it is a well-formed `session-<n>` that `SessionId::parse` accepts.
    let is_work = |id: &str| id.starts_with("work-");
    requested
        .filter(|id| *id != "machine" && !is_work(id))
        .map(str::to_owned)
        .or_else(|| {
            view.selected_session
                .as_deref()
                .filter(|id| !is_work(id))
                .and_then(|id| {
                    crate::capabilities::terminal::SessionId::parse(id)
                        .map(|parsed| parsed.as_str().to_owned())
                })
        })
}

/// The lightweight machine hero: identity and the two doors, not another row of settings cards.
#[allow(dead_code)] // Kept as the tested hero renderer; the final shell places identity in the sidebar.
pub(crate) fn hero(facts: &PanelFacts) -> Markup {
    let linked = facts.console_url.as_deref().filter(|url| !url.is_empty());
    html! {
        section class="hero page-head workspace-hero" {
            div class="hero-identity" {
                p class="eyebrow" { "Device runtime" }
                h1 { "This machine" }
                p class="meta" {
                    span class="chip ok" { "Running" } " · Version " (facts.version) " · " (facts.channel) " · loopback only"
                }
                @if let Some(url) = linked {
                    p class="lede" { "Linked to " span class="mono" { (url) } ". The console can reach this machine from anywhere." }
                } @else {
                    p class="lede" { "Not linked to a console. Enroll once to reach this machine from anywhere." }
                }
            }
            div class="actions" {
                @if let Some(url) = linked {
                    a class="button primary" href=(url) target="_blank" rel="noopener noreferrer" { "Open console" }
                } @else {
                    a class="button primary btn-primary" href="#enroll-form" { "Link this machine to a console" }
                }
                a class="button btn-secondary" href="#machine-details" { "Machine details" }
            }
        }
    }
}

/// A work session is not a terminal: the selector says so in words and marks the option/link so a
/// client can tell the two namespaces apart without parsing the id.
fn session_kind_attr(session: &WorkspaceSession) -> Option<&'static str> {
    (session.kind == "work").then_some("work")
}

fn session_option_label(session: &WorkspaceSession) -> String {
    if session.kind == "work" {
        format!("Work session {}", session.id)
    } else if session.kind.is_empty() {
        format!("Recorded session {}", session.id)
    } else {
        format!("{} {}", session.kind, session.id)
    }
}

fn session_link_label(session: &WorkspaceSession) -> String {
    if session.kind == "work" {
        format!("Work session {}", session.id)
    } else if session.kind.is_empty() {
        format!("Recorded {}", session.id)
    } else {
        format!("{} {}", session.kind, session.id)
    }
}

/// The left AI activity pane: Session selection, current goal/state, bounded natural-language events
/// and their evidence. It renders the same projection the JSON endpoint serves.
pub(crate) fn activity(
    facts: &PanelFacts,
    view: &WorkspaceView,
    requested: Option<&str>,
) -> Markup {
    let selected = view
        .sessions
        .iter()
        .find(|session| view.selected_session.as_deref() == Some(session.id.as_str()));
    html! {
        section id="workspace-events" class="workspace-activity" aria-label="AI activity" {
            header class="workspace-pane-head" {
                h2 { "AI activity" }
            }
            div class="workspace-session-bar" {
                form class="workspace-session-form" method="get" action="/panel" {
                    // R10-365: the filter must stay on the Activity surface, not fall back to the
                    // Overview landing when the form's action drops the view parameter.
                    input type="hidden" name="view" value="activity" {}
                    label for="session-select" { "Activity filter" }
                    select id="session-select" name="session" {
                        option value="machine" selected[view.machine_work] { "Unattributed work" }
                        @if let Some(requested) = requested.filter(|_| view.missing_session) {
                            option value=(requested) selected { "Missing session " (requested) }
                        }
                        @for session in &view.sessions {
                            option value=(session.id) data-kind=[session_kind_attr(session)] selected[view.selected_session.as_deref() == Some(session.id.as_str())] {
                                (session_option_label(session))
                            }
                        }
                    }
                    button type="submit" { "View activity" }
                }
                nav class="workspace-session-links" aria-label="Workspace sessions" {
                    a class="workspace-session-link" href="?view=work&session=machine" data-session="machine"
                        data-active-session=[view.machine_work.then_some("true")]
                        aria-label="Current: unattributed work" { "Current" }
                    @for session in &view.sessions {
                        a class="workspace-session-link"
                            href=(format!("?view=work&session={}", session.id))
                            data-session=(session.id)
                            data-kind=[session_kind_attr(session)]
                            data-active-session=[(view.selected_session.as_deref() == Some(session.id.as_str())).then_some("true")]
                        {
                            (session_link_label(session))
                        }
                    }
                }
            }
            @if !view.audit_unreadable {
                p class="workspace-counts" {
                    span class="chip" { (view.counts.calls) " " (if view.counts.calls == 1 { "call" } else { "calls" }) }
                    span class=(if view.counts.failures > 0 { "chip warn" } else { "chip" }) { (view.counts.failures) " failures" }
                    span class=(if view.counts.refusals > 0 { "chip fail" } else { "chip" }) { (view.counts.refusals) " refused" }
                    @if view.truncated { span class="workspace-counts-caption" { "of newest 200" } }
                }
            }
            @if view.truncated {
                // The counts cover the whole filtered window while the list only paints the newest
                // page, so say both numbers up front: the operations are visible on the first screen
                // and the "100 calls" above them explains itself instead of reading like a blank card.
                p class="workspace-note" id="workspace-bounded"
                  // The audit-tail cut is a tooltip, so the visible sentence can state the counts
                  // without dropping the older-lines explanation for pointer users.
                  title=[facts.audit_truncated.then_some("The newest 200 lines; older lines are not shown.")] {
                    @if view.counts.calls > view.events.len() {
                        "Newest " (view.events.len()) " of " (view.counts.calls) " calls in this window."
                    } @else {
                        (view.counts.calls) " calls in this window."
                    }
                }
            }
            @if view.audit_unreadable {
                div id="workspace-unreadable" {
                    (empty_state("E3", "/panel?view=work"))
                }
            } @else if view.events.is_empty() && view.counts.calls == 0 && !view.missing_session {
                // A named Session with no rows is a filter result (E5), not a claim that the whole
                // machine has never recorded a call (E1). The machine window is E1.
                div id="workspace-empty" {
                    @if view.selected_session.is_some() {
                        (empty_state("E5", "/panel?view=work"))
                    } @else {
                        (empty_state("E1", "/activity"))
                    }
                }
            } @else {
                div class="workspace-event-scroll" {
                    ol class="workspace-event-list" id="workspace-event-list"
                        aria-label="AI activity events"
                        aria-describedby=[view.truncated.then_some("workspace-bounded")] {
                        @for event in &view.events {
                            // One renderer switch, one collapsed summary line, one status dot and
                            // one optional frame link: the typed-card contract of AI Ops UI §4.
                            li class="workspace-event ops-card"
                                data-event-id=(event.id)
                                data-event-key=(event.key)
                                data-group=(event.group)
                                data-ui-card=(ui_card(&event.tool))
                                data-status=(event.status)
                                data-session=[event.session.as_deref()]
                                data-txn=[event.txn.as_deref()]
                            {
                                time class="workspace-event-time"
                                    datetime=(crate::store::format_utc(event.at_ms / 1_000))
                                    title=(crate::store::format_utc(event.at_ms / 1_000))
                                { (event.time) }
                                div class="workspace-event-summary ops-card-summary" {
                                    span class="workspace-event-group" { (event.group) }
                                    p { (event.summary) }
                                    // A frame reference is a link into the artifacts pane, never an
                                    // inlined payload; cards without a frame simply show no anchor.
                                    @if event.tool.starts_with("browser.") || ui_card(&event.tool) == "screenshot" {
                                        a class="ops-card-frame" href=(format!("/panel?view=live&session={}", event.session.as_deref().unwrap_or("machine"))) {
                                            "Frame"
                                        }
                                    }
                                    // A bounded diff is offered only for a write row that recorded
                                    // a path. The id is shared across rows; JS selects by data-path.
                                    @if event.tool == "files.write" {
                                        @if let Some(path) = diff_path_from_args(&event.args) {
                                            button class="files-diff-button" type="button"
                                                data-path=(path)
                                                data-session=(event.session.as_deref().unwrap_or("machine")) {
                                                "Show what changed"
                                            }
                                        }
                                    }
                                }
                                span class=(if event.status == "ok" { "chip ok" } else if event.status == "failed" { "chip fail" } else { "chip warn" }) {
                                    (event_status_label(&event.status))
                                }
                                details class="workspace-event-evidence" {
                                    summary { "Evidence" }
                                    dl {
                                        dt { "Tool" }
                                        dd class="mono" data-evidence="tool" { (event.tool) }
                                        dt { "Arguments" }
                                        dd class="mono" data-evidence="arguments" { (if event.args.is_empty() { "(none recorded)" } else { event.args.as_str() }) }
                                        dt { "Outcome" }
                                        dd data-evidence="outcome" { (if event.outcome.is_empty() { "not recorded" } else { event.outcome.as_str() }) }
                                        dt hidden[event.txn.is_none()] { "Transaction" }
                                        dd class="mono" data-evidence="transaction" hidden[event.txn.is_none()] {
                                            (event.txn.as_deref().unwrap_or("not recorded"))
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            // The explanatory state and the End button follow the operations: the first screen of the
            // card leads with the session selector, the counts and the event list, not with a heading
            // and a disabled button over a clipped window that reads as empty.
            @if view.missing_session {
                p class="workspace-note" role="alert" {
                    "Session " (requested.unwrap_or("(unknown)")) " is not in this workspace window. No other Session was substituted."
                }
            } @else if view.machine_work {
                p class="workspace-session-summary" {
                    h3 { "Showing: unattributed work" }
                    p class="hint" { "Operations with no Session attribution stay here; the panel does not guess an owner." }
                }
            } @else if let Some(session) = selected {
                div class="workspace-session-summary" {
                    h3 { (session.id) }
                    p class="hint" {
                        (session.state) " · " (session.holder)
                        " · started " (if session.started_at_ms == 0 { "just now".to_owned() } else { panel::local_at(session.started_at_ms).map(|at| at.format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_else(|| "time unavailable".to_owned()) })
                    }
                    @if !session.shell.is_empty() {
                        p class="hint mono" { (session.shell) }
                    }
                    @if let Some(goal) = &session.goal {
                        p class="workspace-goal" {
                            span class="claim-badge" { "CLAIM" } " " (goal)
                            @if let Some(by) = &session.goal_by { " · set by " (by) }
                        }
                    } @else {
                        p class="workspace-goal none" { "No goal set." }
                    }
                    @if let Some(id) = &session.open_txn {
                        p class="hint" {
                            "Open transaction " span class="mono" { (id) }
                            @if let Some(purpose) = &session.open_purpose { " — " (purpose) }
                        }
                    }
                    @if let (Some(tool), Some(at)) = (&session.last_call, session.last_call_at_ms) {
                        p class="hint" { "Last call " span class="mono" { (tool) } " · " (panel::local_at(at).map(|at| at.format("%H:%M:%S").to_string()).unwrap_or_default()) }
                    }
                }
            } @else {
                p class="workspace-session-summary none" { "No Session on this machine." }
            }
            button id="session-end" class="workspace-session-end" type="button"
                data-session=[selected.map(|session| session.id.as_str())]
                disabled[selected.as_ref().map_or(true, |session| session.open_txn.is_none())] {
                "End work session"
            }
        }
    }
}

/// The Overview landing's recent Timeline: real rows from the same projection the Activity preset
/// uses, with the closed card vocabulary and one honest empty sentence. There is no second CTA and
/// no session filter here — the "Activity · all cards" chip is the single entry to the full feed.
pub(crate) fn recent_timeline(view: &WorkspaceView, limit: usize) -> Markup {
    if view.audit_unreadable {
        return empty_state("E3", "/panel?view=overview");
    }
    if view.events.is_empty() {
        // One honest sentence, no second CTA: Overview's "What's running now" already owns the
        // device-wide empty sentence and its single Terminal action.
        return html! { p class="timeline-empty hint" { "No recent calls to show yet." } };
    }
    html! {
        ol class="timeline-recent" aria-label="Recent calls" {
            @for event in view.events.iter().take(limit) {
                li class="timeline-recent-row"
                    data-ui-card=(ui_card(&event.tool))
                    data-status=(event.status) {
                    time datetime=(crate::store::format_utc(event.at_ms / 1_000))
                        title=(crate::store::format_utc(event.at_ms / 1_000)) { (event.time) }
                    span class="timeline-recent-group" { (event.group) }
                    span class="timeline-recent-summary" { (event.summary) }
                }
            }
        }
    }
}

/// The right Live view. Terminal and Browser keep their live surfaces; Files is a read-only directory
/// listing whose first paint stays explicitly loading until the bounded panel endpoint confirms it.
/// The artifacts pane is the only payload surface (AI Ops UI §2.1). Cards link here; links name
/// the four artifact kinds without inlining a payload, and a machine with no recorded artifact
/// says so instead of painting a placeholder frame.
pub(crate) fn artifacts(view: &WorkspaceView) -> Markup {
    let browser = view
        .events
        .iter()
        .any(|event| event.tool.starts_with("browser."));
    let shot = view
        .events
        .iter()
        .any(|event| ui_card(&event.tool) == "screenshot");
    let diff = view.events.iter().any(|event| event.tool == "files.write");
    let log = view
        .events
        .iter()
        .any(|event| event.tool.starts_with("runs."));
    html! {
        section class="ops-artifacts" aria-label="Artifacts" {
            h2 { "Artifacts" }
            ul class="ops-artifact-links" {
                @if browser {
                    li { a href="/panel?view=live#browser-pane" { "Viewport · frame" } }
                }
                @if shot {
                    li { span { "Screenshot · recorded" } }
                }
                @if diff {
                    li { a href="/panel?view=live#file-diff-pane" { "Diff · recorded write" } }
                }
                @if log {
                    li { span { "Release/CI log · recorded" } }
                }
            }
            @if !browser && !shot && !diff && !log {
                p class="hint" { "No artifact has been recorded in this window." }
            }
        }
    }
}

#[allow(dead_code)] // Kept as the tested live renderer; the final shell wraps it in one full-width view.
pub(crate) fn live_view(
    selected_terminal: Option<&str>,
    initial_view: &str,
    terminal: Markup,
    diff_trigger: Option<(&str, &str)>,
) -> Markup {
    html! {
        section class="workspace-live" aria-label="Live view" {
            header class="workspace-pane-head" {
                h2 { "Live view" }
                span class="chip ok workspace-status-chip is-idle" id="workspace-status" role="status" aria-live="polite" { "Live" }
                button id="follow-current" class="btn-toggle" type="button" aria-pressed="true" title="Follow the live operation" { "Following live" }
            }
            div id="live-tabs" role="tablist" aria-label="Live resource" {
                button id="terminal-tab" class="live-tab" type="button" role="tab"
                    aria-selected=(if initial_view == "terminal" { "true" } else { "false" }) aria-controls="terminal-pane" data-view="terminal" { "Terminal" }
                button id="browser-tab" class="live-tab" type="button" role="tab"
                    aria-selected=(if initial_view == "browser" { "true" } else { "false" }) aria-controls="browser-pane" data-view="browser" { "Browser" }
                button id="files-tab" class="live-tab" type="button" role="tab"
                    aria-selected=(if initial_view == "files" { "true" } else { "false" }) aria-controls="files-pane" data-view="files" {
                    "Files"
                }
                button id="ops-tab" class="live-tab" type="button" role="tab"
                    aria-selected=(if initial_view == "operations" { "true" } else { "false" }) aria-controls="ops-pane" data-view="operations" {
                    "Operations"
                }
            }
            section id="terminal-pane" class="workspace-view-pane" role="tabpanel"
                aria-labelledby="terminal-tab" hidden[initial_view != "terminal"] data-session=[selected_terminal] {
                (terminal)
            }
            section id="browser-pane" class="workspace-view-pane" role="tabpanel"
                aria-labelledby="browser-tab" hidden[initial_view != "browser"] {
                div class="browser-controls" {
                    label for="browser-targets" { "Browser tab" }
                    select id="browser-targets" aria-label="Browser tab" {}
                    div class="browser-address-row" {
                        label for="browser-address" { "Address" }
                        input id="browser-address" type="text" inputmode="url" autocomplete="off" spellcheck="false" placeholder="https://example.test" aria-label="Browser address" aria-describedby="browser-address-hint";
                        span id="browser-address-hint" class="browser-address-hint" aria-live="polite" {}
                        button id="browser-open" type="button" { "Open new tab" }
                    }
                    div class="browser-actions" role="group" aria-label="Browser controls" {
                        button id="browser-navigate" type="button" { "Navigate" }
                        button id="browser-close" type="button" { "Close tab" }
                        button id="browser-stop" type="button" { "Stop browser" }
                    }
                }
                p id="browser-operation" role="status" aria-live="polite" { "Browser idle" }
                div class="browser-stage" {
                    img id="browser-frame" alt="Live frame of the selected browser tab" hidden;
                    p id="browser-placeholder" class="workspace-disabled" { "Choose an open browser tab to view its live frame, or open a new tab above." }
                }
                p id="browser-status" role="status" aria-live="polite" { "No browser action yet." }
                p id="browser-frame-time" class="hint" { "No frame received." }
            }
            section id="files-pane" class="workspace-view-pane" role="tabpanel"
                aria-labelledby="files-tab" hidden[initial_view != "files"] data-path="" {
                nav id="files-breadcrumbs" class="files-breadcrumbs" aria-label="Workspace breadcrumbs" {
                    ol class="files-breadcrumb-list" {
                        li {
                            // A breadcrumb is a location, not a page: only ONE `aria-current="page"`
                            // token belongs to the document's route navigation (AI Ops UI §7.1).
                            button type="button" class="files-breadcrumb" data-path="" aria-current="location" disabled {
                                "workspace"
                            }
                        }
                    }
                }
                p id="files-status" class="files-status" role="status" aria-live="polite" data-state="loading" tabindex="-1" {
                    "Loading workspace files…"
                }
                button id="files-retry" class="files-retry" type="button" hidden { "Retry files" }
                ul id="files-list" class="files-list" aria-label="Workspace files" hidden {}
                // The preview stays hidden until a bounded answer succeeds. Its <pre> keeps file
                // content out of the semantic tree; only the controls and status are named there.
                section id="files-preview-pane" class="files-preview" hidden {
                    p id="files-preview-status" class="files-preview-status" role="status" aria-live="polite" data-state="loading" tabindex="-1" {
                        "Loading workspace preview…"
                    }
                    button id="files-preview-close" class="files-preview-close" type="button" hidden { "Close preview" }
                    pre id="files-preview-text" class="files-preview-text" tabindex="0" aria-label="Workspace preview text" {}
                }
                // The diff trigger belongs to the Files tool, not to the Work view's event row:
                // in the flat IA the two views are never open at once. The event row still carries a
                // class-delegated control; this one is the keyboard-reachable Files trigger.
                @if let Some((path, session)) = diff_trigger {
                    button id="file-diff" class="files-diff-button" type="button"
                        data-path=(path) data-session=(session) { "Show what changed" }
                }
                // One shared diff pane, closed until a bounded diff answer succeeds. Its <pre>
                // keeps diff content out of the semantic tree, exactly like the preview's, and no
                // second id is minted per write row.
                section id="file-diff-pane" class="files-diff" hidden {
                    p id="file-diff-status" class="files-diff-status" role="status" aria-live="polite" data-state="loading" tabindex="-1" {
                        "Loading file diff…"
                    }
                    button id="file-diff-close" class="files-diff-close" type="button" hidden { "Close diff" }
                    pre id="file-diff-text" class="files-diff-text" tabindex="0" aria-label="Workspace diff text" {}
                }
            }
            section id="ops-pane" class="workspace-view-pane" role="tabpanel"
                aria-labelledby="ops-tab" hidden[initial_view != "operations"] {
                p id="ops-status" class="ops-status" role="status" aria-live="polite" data-state="loading" tabindex="-1" {
                    "Loading operations…"
                }
                ul id="ops-list" class="ops-list" aria-label="Operations" hidden {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::{PanelFacts, SessionFacts, TxnFact};
    use serde_json::json;

    const AT: u64 = 1_761_566_400_000;
    const TEST_BOOT: &str = "test-boot";

    fn session(id: &str, alive: bool, last_call_at_ms: Option<u64>) -> SessionFacts {
        SessionFacts {
            kind: "pty".to_owned(),
            shell: "bash".to_owned(),
            id: id.to_owned(),
            holder: "the operator".to_owned(),
            goal: None,
            goal_by: None,
            open_txn: None,
            open_purpose: None,
            last_call: last_call_at_ms.map(|_| "terminal.write".to_owned()),
            last_call_at_ms,
            alive,
        }
    }

    fn txn(id: &str, session_id: &str, state: &str, started_at_ms: u64) -> TxnFact {
        TxnFact {
            id: id.to_owned(),
            session: Some(session_id.to_owned()),
            state: state.to_owned(),
            started_at_ms,
            retained: true,
            ..TxnFact::default()
        }
    }

    fn facts() -> PanelFacts {
        PanelFacts {
            version: "test".to_owned(),
            channel: "test".to_owned(),
            sha256: "test".to_owned(),
            pid: 1,
            data_dir: "/tmp/summrise-test".to_owned(),
            mcp_endpoint: "http://127.0.0.1:18080/mcp".to_owned(),
            token_file: "/tmp/summrise-test/panel-token".to_owned(),
            token_command: "cat /tmp/summrise-test/panel-token".to_owned(),
            state: None,
            events: Vec::new(),
            audit: Some(Vec::new()),
            audit_truncated: false,
            console_attempt: None,
            console_url: None,
            sessions: Vec::new(),
            txns: Vec::new(),
            panel_token: "test-panel-token".to_owned(),
        }
    }

    #[test]
    fn workspace_adapter_copies_only_contract_fields() {
        let mut facts = facts();
        facts.console_url = Some("https://console.test".to_owned());
        facts.sessions = vec![session("session-a", true, Some(AT))];
        facts.txns = vec![txn("txn-a", "session-a", "working", AT)];
        facts.audit = Some(vec![begin(
            1,
            AT,
            "terminal.write",
            Some("txn-a"),
            Some("session=session-a command=echo fixture"),
        )]);

        let wire = serde_json::to_value(workspace_facts(&facts, TEST_BOOT, AT)).unwrap();
        let fields: std::collections::BTreeSet<_> = wire
            .as_object()
            .expect("workspace facts object")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            fields,
            std::collections::BTreeSet::from([
                "source_boot",
                "now_ms",
                "sessions",
                "txns",
                "audit",
                "audit_truncated",
            ])
        );
        assert_eq!(wire["source_boot"], TEST_BOOT);
        assert_eq!(wire["now_ms"], AT);
        assert!(!wire.to_string().contains("test-panel-token"));
        assert!(!wire.to_string().contains("https://console.test"));
        assert!(!wire.to_string().contains("/tmp/summrise-test"));
        for forbidden in [
            "panel_token",
            "data_dir",
            "token_file",
            "token_command",
            "mcp_endpoint",
            "console_url",
            "console_attempt",
            "version",
            "channel",
            "sha256",
            "pid",
            "state",
            "events",
        ] {
            assert!(wire.get(forbidden).is_none(), "{forbidden} leaked");
        }
    }

    fn work_txn(id: &str, work: &str, state: &str) -> TxnFact {
        TxnFact {
            id: id.to_owned(),
            purpose: "browser-only work".to_owned(),
            author: "the panel".to_owned(),
            work_session: Some(work.to_owned()),
            state: state.to_owned(),
            started_at_ms: AT,
            retained: true,
            ..TxnFact::default()
        }
    }

    #[test]
    fn terminal_session_never_attaches_a_work_id() {
        let mut facts = facts();
        let work = "work-bee001-1";
        facts.txns = vec![work_txn("txn-w", work, "working")];
        let view = project(&facts, Some(work), WORKSPACE_EVENTS, TEST_BOOT);
        assert_eq!(view.selected_session.as_deref(), Some(work));
        assert_eq!(terminal_session(&view, Some(work)), None);
        assert_eq!(terminal_session(&view, None), None);
        assert_eq!(
            terminal_session(&view, Some("session-7")),
            Some("session-7".to_owned())
        );
    }

    #[test]
    fn selector_marks_work_sessions_with_kind_and_label() {
        let mut facts = facts();
        let work = "work-bee001-1";
        facts.txns = vec![work_txn("txn-w", work, "working")];
        let html = panel::page(&facts, Some(work), TEST_BOOT).into_string();
        assert!(
            html.contains("data-kind=\"work\""),
            "the selector marks work sessions: {html}"
        );
        assert!(
            html.contains(&format!("Work session {work}")),
            "the selector labels the work session: {html}"
        );
    }

    #[test]
    fn workspace_projection_exposes_only_minimal_v1_wire_fields() {
        let mut facts = facts();
        facts.audit = Some(vec![begin(
            1,
            AT,
            "files.write",
            None,
            Some("path=/tmp/notes.txt"),
        )]);

        let wire = serde_json::to_value(project(
            &facts,
            Some("machine"),
            WORKSPACE_EVENTS,
            TEST_BOOT,
        ))
        .unwrap();
        let fields: std::collections::BTreeSet<_> = wire
            .as_object()
            .expect("workspace object")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            fields,
            std::collections::BTreeSet::from([
                "schema_version",
                "selected_session",
                "machine_work",
                "missing_session",
                "audit_unreadable",
                "sessions",
                "events",
                "counts",
                "truncated",
            ])
        );
        assert_eq!(wire["schema_version"], 1);

        let event = &wire["events"][0];
        let event_fields: std::collections::BTreeSet<_> = event
            .as_object()
            .expect("workspace event object")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            event_fields,
            std::collections::BTreeSet::from([
                "id",
                "at_ms",
                "time",
                "tool",
                "group",
                "summary",
                "status",
                "session",
                "txn",
                "args",
                "outcome",
                "source_boot",
                "key",
            ])
        );
        assert_eq!(event["source_boot"], TEST_BOOT);
        assert_eq!(event["key"], "test-boot:1");
        assert!(!wire.to_string().contains("test-panel-token"));
        assert!(wire.get("panel_token").is_none());
        assert!(wire.get("data_dir").is_none());
        assert!(wire.get("token_file").is_none());
        assert!(wire.get("mcp_endpoint").is_none());
        assert!(wire.get("console_url").is_none());
    }

    #[test]
    fn workspace_render_draws_natural_activity_and_honest_counts() {
        let mut facts = facts();
        facts.sessions = vec![session("session-a", true, Some(AT))];
        facts.audit = Some(vec![
            begin(1, AT, "terminal.create", None, Some("session=session-a")),
            end(1, AT + 1_000, true, "opened"),
        ]);

        let html = panel::page(&facts, None, TEST_BOOT).into_string();
        let start = html
            .find("id=\"workspace-events\"")
            .expect("the activity landmark is rendered");
        let activity = &html[start..];
        assert!(activity.contains("Opened a terminal"), "{activity}");
        assert!(activity.contains("data-event-id=\"1\""), "{activity}");
        assert!(
            activity.contains("data-event-key=\"test-boot:1\""),
            "{activity}"
        );
        assert!(activity.contains("data-status=\"ok\""), "{activity}");
        assert!(activity.contains("1 call"), "{activity}");
        assert!(activity.contains("0 failures"), "{activity}");
        assert!(activity.contains("0 refused"), "{activity}");
        assert!(!activity.contains("<li class=\"timeline-row"));
    }

    #[test]
    fn workspace_ssr_first_paint_follows_the_latest_browser_or_terminal_event() {
        let mut facts = facts();
        facts.audit = Some(vec![
            begin(2, AT + 1_000, "browser.open", Some("txn-b"), None),
            end(2, AT + 1_001, true, "opened"),
            begin(1, AT, "terminal.write", None, Some("session=session-a")),
            end(1, AT + 1, true, "typed"),
        ]);
        facts.sessions = vec![session("session-a", true, Some(AT))];
        facts.txns = vec![txn("txn-b", "session-a", "working", AT)];
        let html = panel::page(&facts, Some("session-a"), TEST_BOOT).into_string();
        let browser_tab = html
            .split("id=\"browser-tab\"")
            .nth(1)
            .unwrap()
            .split('>')
            .next()
            .unwrap();
        let terminal_pane = html
            .split("id=\"terminal-pane\"")
            .nth(1)
            .unwrap()
            .split('>')
            .next()
            .unwrap();
        assert!(
            browser_tab.contains("aria-selected=\"true\""),
            "{browser_tab}"
        );
        assert!(terminal_pane.contains("hidden"), "{terminal_pane}");

        facts.audit = Some(vec![
            begin(
                3,
                AT + 2_000,
                "terminal.write",
                None,
                Some("session=session-a"),
            ),
            end(3, AT + 2_001, true, "typed"),
            begin(2, AT + 1_000, "browser.open", Some("txn-b"), None),
            end(2, AT + 1_001, true, "opened"),
        ]);
        let html = panel::page(&facts, Some("session-a"), TEST_BOOT).into_string();
        let terminal_tab = html
            .split("id=\"terminal-tab\"")
            .nth(1)
            .unwrap()
            .split('>')
            .next()
            .unwrap();
        let browser_pane = html
            .split("id=\"browser-pane\"")
            .nth(1)
            .unwrap()
            .split('>')
            .next()
            .unwrap();
        assert!(
            terminal_tab.contains("aria-selected=\"true\""),
            "{terminal_tab}"
        );
        assert!(browser_pane.contains("hidden"), "{browser_pane}");
    }

    #[test]
    fn workspace_end_session_control_is_enabled_only_for_a_working_selected_session() {
        let mut facts = facts();
        facts.sessions = vec![session("session-a", true, None)];
        let html = panel::page(&facts, Some("session-a"), TEST_BOOT).into_string();
        let button = html
            .split("id=\"session-end\"")
            .nth(1)
            .unwrap()
            .split('>')
            .next()
            .unwrap();
        assert!(button.contains("data-session=\"session-a\""));
        assert!(button.contains("disabled"));

        facts.sessions[0].open_txn = Some("txn-a".to_owned());
        let html = panel::page(&facts, Some("session-a"), TEST_BOOT).into_string();
        let button = html
            .split("id=\"session-end\"")
            .nth(1)
            .unwrap()
            .split('>')
            .next()
            .unwrap();
        assert!(!button.contains("disabled"));

        for requested in [Some("machine"), Some("session-missing")] {
            let html = panel::page(&facts, requested, TEST_BOOT).into_string();
            let button = html
                .split("id=\"session-end\"")
                .nth(1)
                .unwrap()
                .split('>')
                .next()
                .unwrap();
            assert!(button.contains("disabled"), "{requested:?}: {button}");
        }
    }

    #[test]
    fn workspace_render_evidence_cells_have_stable_live_update_hooks() {
        let mut facts = facts();
        facts.sessions = vec![session("session-a", true, Some(AT))];
        facts.audit = Some(vec![
            begin(1, AT, "terminal.create", None, Some("session=session-a")),
            end(1, AT + 1_000, true, "opened"),
        ]);

        let html = panel::page(&facts, None, TEST_BOOT).into_string();
        let activity = html
            .split("id=\"workspace-events\"")
            .nth(1)
            .expect("the activity landmark is rendered");
        for hook in ["tool", "arguments", "outcome", "transaction"] {
            assert!(
                activity.contains(&format!("data-evidence=\"{hook}\"")),
                "missing {hook} evidence hook: {activity}"
            );
        }
        assert_eq!(
            activity
                .matches("class=\"workspace-event-evidence\"")
                .count(),
            1,
            "one event must start with exactly one Evidence disclosure: {activity}"
        );
        assert!(
            activity.contains("<dt hidden>Transaction</dt>")
                && activity.contains("data-evidence=\"transaction\" hidden"),
            "the Transaction cell must exist but stay hidden without a transaction: {activity}"
        );
    }

    #[test]
    fn workspace_empty_note_names_only_what_the_view_is_missing() {
        // A named Session with no rows is a filter result (E5), not a claim about the device.
        let mut session_view = facts();
        session_view.sessions = vec![session("session-a", false, None)];
        let html = panel::page(&session_view, Some("session-a"), TEST_BOOT).into_string();
        assert!(html.contains("No steps match these filters."), "{html}");
        assert!(html.contains("data-empty-key=\"E5\""), "{html}");
        assert!(!html.contains("data-empty-key=\"E1\""), "{html}");

        // Machine work (and a device with nothing attributed yet) is the E1 no-call state.
        assert!(panel::page(&facts(), None, TEST_BOOT)
            .into_string()
            .contains("data-empty-key=\"E1\""));

        // A named-but-absent Session says nothing about either scope.
        let missing = panel::page(&session_view, Some("session-missing"), TEST_BOOT).into_string();
        assert!(!missing.contains("id=\"workspace-empty\""), "{missing}");
        assert!(!missing.contains("data-empty-key="), "{missing}");
    }

    #[test]
    fn workspace_render_distinguishes_unreadable_audit_and_machine_work() {
        let mut unreadable = facts();
        unreadable.audit = None;
        let html = panel::page(&unreadable, None, TEST_BOOT).into_string();
        assert!(html.contains("id=\"workspace-unreadable\""));
        assert!(html.contains("data-empty-key=\"E3\""));
        assert!(html.contains(
            "The activity record could not be read. Nothing is shown until it is available."
        ));
        assert!(!html.contains("data-empty-key=\"E1\""));

        let empty = panel::page(&facts(), None, TEST_BOOT).into_string();
        assert!(empty.contains("id=\"workspace-empty\""));
        assert!(empty.contains("data-empty-key=\"E1\""));
        assert!(empty.contains("No call has been recorded on this machine yet."));
        assert!(!empty.contains("The activity record could not be read."));

        let mut missing = facts();
        missing.sessions = vec![session("session-a", true, Some(AT))];
        let html = panel::page(&missing, Some("session-missing"), TEST_BOOT).into_string();
        assert!(html.contains("role=\"alert\""));
        assert!(html.contains("Session session-missing is not in this workspace window."));
        // The requested Session is absent, so neither the device-wide nor the Session-wide emptiness
        // claim is knowable. The alert carries the state; the list area stays silent.
        assert!(!html.contains("id=\"workspace-empty\""));
        assert!(!html.contains("data-empty-key="));
        assert!(!html.contains("id=\"workspace-unreadable\""));

        let mut machine = facts();
        machine.audit = Some(vec![
            begin(2, AT, "runs.exec", None, Some("command=cargo test")),
            end(2, AT + 1_000, true, "exit status 0"),
        ]);
        let html = panel::page(&machine, None, TEST_BOOT).into_string();
        let start = html
            .find("id=\"workspace-events\"")
            .expect("the activity landmark is rendered");
        let activity = &html[start..];
        assert!(activity.contains("Unattributed work"), "{activity}");
        assert!(activity.contains("Ran a command"), "{activity}");
    }

    /// The first screen of the card must lead with the operations, not with a heading and a disabled
    /// button above a clipped window. The user-reported 2.0.33 screenshot showed the selector, the
    /// Machine work explanation, the End button and the counts with no visible rows: reordering puts
    /// the same SSR rows (ids/classes/ARIA unchanged) ahead of both trailing controls.
    #[test]
    fn workspace_render_puts_operations_before_the_state_explanation_and_end_button() {
        let mut machine = facts();
        machine.audit = Some(vec![
            begin(2, AT, "runs.exec", None, Some("command=cargo test")),
            end(2, AT + 1_000, true, "exit status 0"),
        ]);
        let html = panel::page(&machine, None, TEST_BOOT).into_string();
        let list = html
            .find(r#"<ol class="workspace-event-list""#)
            .expect("the event list renders on the first screen");
        let explanation = html
            .find("Operations with no Session attribution stay here")
            .expect("the Machine work explanation still renders");
        let end = html
            .find(r#"id="session-end""#)
            .expect("the End work session control still renders");
        let counts = html
            .find(r#"class="workspace-counts""#)
            .expect("the counts row renders");
        assert!(
            counts < list,
            "counts must sit above the operations: {html}"
        );
        assert!(
            list < explanation,
            "the operations must precede the Machine work explanation: {html}"
        );
        assert!(
            list < end,
            "the operations must precede the End work session button: {html}"
        );
        assert!(
            html.contains("<h3>Showing: unattributed work</h3>"),
            "{html}"
        );
    }

    /// Counts are over the whole filtered window; the list paints at most fifty rows. The bounded
    /// note has to state both numbers so a clipped window cannot read like an empty card.
    #[test]
    fn workspace_bounded_note_states_the_window_count_and_the_rendered_page() {
        let mut many = facts();
        let mut audit = Vec::new();
        for id in 1..=55u64 {
            audit.push(begin(id, AT + id * 1_000, "files.write", None, None));
        }
        many.audit = Some(audit);
        many.audit_truncated = true;
        let html = panel::page(&many, None, TEST_BOOT).into_string();
        assert!(
            html.contains("Newest 50 of 55 calls in this window."),
            "the bounded note must state both the rendered page and the window count: {html}"
        );
        assert!(
            html.contains(r#"title="The newest 200 lines; older lines are not shown.""#),
            "the audit-tail cut stays explained in the note's tooltip: {html}"
        );

        let mut few = facts();
        few.audit = Some(vec![
            begin(1, AT, "files.write", None, None),
            begin(2, AT + 1_000, "files.write", None, None),
            begin(3, AT + 2_000, "files.write", None, None),
        ]);
        few.audit_truncated = true;
        let html = panel::page(&few, None, TEST_BOOT).into_string();
        assert!(
            html.contains("3 calls in this window."),
            "a bounded window with no hidden page states its count: {html}"
        );
    }

    /// Defensive truthfulness guard for a mixed snapshot: an empty note is only honest when the
    /// window itself recorded no calls. Otherwise the (possibly empty) list and bounded note render.
    #[test]
    fn workspace_empty_note_is_suppressed_when_counts_disagree_with_zero_rows() {
        let facts = facts();
        let mut view = project(&facts, None, 50, TEST_BOOT);
        assert!(view.events.is_empty());
        assert_eq!(view.counts.calls, 0);
        view.truncated = true;

        let empty = activity(&facts, &view, None).into_string();
        assert!(empty.contains(r#"id="workspace-empty""#), "{empty}");

        view.counts.calls = 7;
        let inconsistent = activity(&facts, &view, None).into_string();
        assert!(
            !inconsistent.contains(r#"id="workspace-empty""#),
            "a positive count must not be described as an empty device: {inconsistent}"
        );
        assert!(
            inconsistent.contains(r#"<ol class="workspace-event-list""#),
            "the list still renders with zero rows: {inconsistent}"
        );
        assert!(
            inconsistent.contains("Newest 0 of 7 calls in this window."),
            "the bounded note explains the disagreement: {inconsistent}"
        );
        assert!(
            !inconsistent.contains("No call has been recorded on this machine."),
            "{inconsistent}"
        );
    }

    #[test]
    fn workspace_selection_explicit_known_session_wins() {
        let sessions = vec![session("session-a", true, Some(AT))];
        let txns = vec![txn("txn-b", "session-b", "committed", AT + 1_000)];

        assert_eq!(
            crate::activity::select_session(&sessions, &txns, Some("session-a")),
            Some("session-a".to_owned())
        );
    }

    #[test]
    fn workspace_selection_unknown_session_selects_nothing() {
        let sessions = vec![session("session-a", true, Some(AT))];
        let txns = Vec::new();

        assert_eq!(
            crate::activity::select_session(&sessions, &txns, Some("session-missing")),
            None
        );
    }

    #[test]
    fn workspace_selection_working_live_session_beats_newer_idle_session() {
        let mut working = session("session-working", true, Some(AT));
        working.open_txn = Some("txn-working".to_owned());
        let sessions = vec![working, session("session-idle", true, Some(AT + 60_000))];
        let txns = vec![txn("txn-working", "session-working", "working", AT)];

        assert_eq!(
            crate::activity::select_session(&sessions, &txns, None),
            Some("session-working".to_owned())
        );
    }

    #[test]
    fn workspace_selection_newest_live_session_wins_without_working_session() {
        let sessions = vec![
            session("session-older", true, Some(AT)),
            session("session-newer", true, Some(AT + 1_000)),
        ];

        assert_eq!(
            crate::activity::select_session(&sessions, &[], None),
            Some("session-newer".to_owned())
        );
    }

    #[test]
    fn workspace_selection_newest_transaction_only_session_wins_without_live_session() {
        let txns = vec![
            txn("txn-older", "session-older", "committed", AT),
            txn("txn-newer", "session-newer", "committed", AT + 1_000),
        ];

        assert_eq!(
            crate::activity::select_session(&[], &txns, None),
            Some("session-newer".to_owned())
        );
    }

    #[test]
    fn workspace_selection_machine_is_not_a_session() {
        let view = project(&facts(), Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);

        assert!(view.machine_work);
        assert_eq!(view.selected_session, None);
        assert!(!view.missing_session);
    }

    fn begin(
        id: u64,
        at: u64,
        tool: &str,
        txn: Option<&str>,
        args: Option<&str>,
    ) -> serde_json::Value {
        json!({
            "id": id,
            "ts_ms": at,
            "event": "begin",
            "tool": tool,
            "decision": "allow",
            "transport": "panel",
            "txn": txn,
            "args": args,
        })
    }

    fn end(id: u64, at: u64, ok: bool, outcome: &str) -> serde_json::Value {
        json!({
            "id": id,
            "ts_ms": at,
            "event": "end",
            "ok": ok,
            "outcome": outcome,
            "error_kind": if ok { None } else { Some("tool_failed") },
        })
    }

    #[test]
    fn workspace_projection_browser_call_uses_its_transaction_session() {
        let mut facts = facts();
        facts.txns = vec![txn("txn-b", "session-b", "committed", AT)];
        facts.audit = Some(vec![begin(
            1,
            AT + 1_000,
            "browser.open",
            Some("txn-b"),
            Some("url=https://example.test"),
        )]);

        let view = project(&facts, Some("session-b"), WORKSPACE_EVENTS, TEST_BOOT);

        assert_eq!(view.events.len(), 1);
        assert_eq!(view.events[0].session.as_deref(), Some("session-b"));
        assert_eq!(view.events[0].txn.as_deref(), Some("txn-b"));
    }

    #[test]
    fn workspace_projection_terminal_call_uses_its_session_argument() {
        let mut facts = facts();
        facts.sessions = vec![session("session-a", true, Some(AT))];
        facts.audit = Some(vec![begin(
            1,
            AT + 1_000,
            "terminal.write",
            None,
            Some("session=session-a command=echo-ready"),
        )]);

        let view = project(&facts, Some("session-a"), WORKSPACE_EVENTS, TEST_BOOT);

        assert_eq!(view.events.len(), 1);
        assert_eq!(view.events[0].session.as_deref(), Some("session-a"));
    }

    #[test]
    fn workspace_projection_unscoped_file_call_appears_only_in_machine_work() {
        let mut facts = facts();
        facts.sessions = vec![session("session-a", true, Some(AT))];
        facts.audit = Some(vec![begin(
            1,
            AT + 1_000,
            "files.write",
            None,
            Some("path=/tmp/notes.txt"),
        )]);

        let session_view = project(&facts, Some("session-a"), WORKSPACE_EVENTS, TEST_BOOT);
        let machine_view = project(&facts, Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);

        assert!(session_view.events.is_empty());
        assert_eq!(machine_view.events.len(), 1);
        assert_eq!(machine_view.events[0].session, None);
    }

    #[test]
    fn workspace_projection_working_transaction_survives_missing_declaration_row() {
        let mut working = session("session-a", true, None);
        working.open_txn = Some("txn-working".to_owned());
        let mut facts = facts();
        facts.sessions = vec![working];
        facts.txns = vec![txn("txn-working", "session-a", "working", AT)];
        facts.audit = Some(vec![begin(
            1,
            AT + 1_000,
            "browser.open",
            Some("txn-working"),
            Some("url=https://example.test"),
        )]);

        let view = project(&facts, None, WORKSPACE_EVENTS, TEST_BOOT);

        assert_eq!(view.selected_session.as_deref(), Some("session-a"));
        assert_eq!(view.events.len(), 1);
        assert_eq!(view.events[0].session.as_deref(), Some("session-a"));
    }

    #[test]
    fn workspace_transaction_only_session_uses_the_newest_working_record() {
        let mut older = txn("txn-older", "session-recorded", "working", AT);
        older.purpose = "older purpose".to_owned();
        let mut newer = txn("txn-newer", "session-recorded", "working", AT + 1_000);
        newer.purpose = "newest purpose".to_owned();
        let mut facts = facts();
        facts.txns = vec![older, newer];

        let view = project(
            &facts,
            Some("session-recorded"),
            WORKSPACE_EVENTS,
            TEST_BOOT,
        );
        let session = view
            .sessions
            .iter()
            .find(|session| session.id == "session-recorded")
            .expect("recorded Session");
        assert_eq!(session.state, "working");
        assert_eq!(session.open_txn.as_deref(), Some("txn-newer"));
        assert_eq!(session.open_purpose.as_deref(), Some("newest purpose"));
        let html = panel::page(&facts, Some("session-recorded"), TEST_BOOT).into_string();
        assert!(html.contains("working ·"));
        assert!(html.contains("txn-newer") && html.contains("newest purpose"));
    }

    #[test]
    fn workspace_created_session_with_zero_start_time_says_just_now_not_1970() {
        let mut facts = facts();
        facts.sessions = vec![session("session-created", true, None)];
        let html = panel::page(&facts, Some("session-created"), TEST_BOOT).into_string();
        assert!(html.contains("started just now"), "{html}");
        assert!(!html.contains("1970"), "{html}");
    }

    #[test]
    fn workspace_projection_session_states_are_derived_from_live_and_recorded_facts() {
        let mut working = session("session-working", true, None);
        working.open_txn = Some("txn-working".to_owned());
        let mut facts = facts();
        facts.sessions = vec![
            session("session-created", true, None),
            working,
            session("session-idle", true, Some(AT)),
        ];
        facts.txns = vec![
            txn("txn-working", "session-working", "working", AT),
            txn("txn-closed", "session-closed", "committed", AT + 1_000),
        ];

        let view = project(&facts, Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);
        let state = |id: &str| {
            view.sessions
                .iter()
                .find(|session| session.id == id)
                .map(|session| session.state.as_str())
        };

        assert_eq!(state("session-working"), Some("working"));
        assert_eq!(state("session-created"), Some("created"));
        assert_eq!(state("session-idle"), Some("idle"));
        assert_eq!(state("session-closed"), Some("closed"));
    }

    #[test]
    fn workspace_projection_excludes_polling_reads_but_keeps_visible_actions() {
        let visible = [
            "terminal.create",
            "terminal.write",
            "terminal.close",
            "browser.open",
            "browser.navigate",
            "browser.close",
            "browser.shutdown",
        ];
        let polling = [
            "terminal.read",
            "terminal.resize",
            "browser.cast",
            "browser.screenshot",
        ];
        let mut facts = facts();
        let mut audit = Vec::new();
        for (index, tool) in visible.iter().chain(polling.iter()).enumerate() {
            audit.push(begin(
                index as u64 + 1,
                AT + index as u64 * 1_000,
                tool,
                None,
                None,
            ));
        }
        facts.audit = Some(audit);

        let view = project(&facts, Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);
        let mut tools: Vec<&str> = view
            .events
            .iter()
            .map(|event| event.tool.as_str())
            .collect();
        let mut expected = visible;
        tools.sort_unstable();
        expected.sort_unstable();

        assert_eq!(tools, expected);
    }

    #[test]
    fn workspace_projection_orders_caps_and_counts_the_whole_filtered_window() {
        let mut facts = facts();
        let mut audit = Vec::new();
        for id in 1..=55u64 {
            let mut row = begin(id, AT + id * 1_000, "files.write", None, None);
            let denied = id % 7 == 0;
            if denied {
                row["decision"] = json!("deny");
            }
            audit.push(row);
            if !denied {
                let ok = id % 10 != 0;
                audit.push(end(id, AT + id * 1_000 + 1, ok, "done"));
            }
        }
        facts.audit = Some(audit);

        let view = project(&facts, Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);
        let page = project(&facts, Some("machine"), 2, TEST_BOOT);

        assert_eq!(view.events.len(), 50);
        assert_eq!(view.events.first().map(|event| event.id), Some(55));
        assert_eq!(view.events.last().map(|event| event.id), Some(6));
        assert_eq!(view.counts.calls, 55);
        assert_eq!(view.counts.failures, 5);
        assert_eq!(view.counts.refusals, 7);
        assert!(view.truncated);
        assert_eq!(page.events.len(), 2);
        assert_eq!(page.counts, view.counts);
        assert!(page.truncated);
    }

    #[test]
    fn workspace_projection_running_call_updates_to_failed_without_changing_id() {
        let mut facts = facts();
        facts.audit = Some(vec![begin(
            1,
            AT + 1_000,
            "files.write",
            None,
            Some("path=/tmp/notes.txt"),
        )]);

        let running = project(&facts, Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);
        assert_eq!(running.events.len(), 1);
        assert_eq!(running.events[0].status, "running");
        let running_wire = serde_json::to_value(&running).unwrap();
        assert_eq!(running_wire["schema_version"], 1);
        assert_eq!(running_wire["events"][0]["source_boot"], TEST_BOOT);
        assert_eq!(running_wire["events"][0]["key"], "test-boot:1");

        facts
            .audit
            .as_mut()
            .unwrap()
            .push(end(1, AT + 2_000, false, "exit status 1"));
        let failed = project(&facts, Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);
        assert_eq!(failed.events.len(), 1);
        assert_eq!(failed.events[0].id, running.events[0].id);
        assert_eq!(failed.events[0].status, "failed");
        assert_eq!(failed.events[0].outcome, "exit status 1");
        let failed_wire = serde_json::to_value(&failed).unwrap();
        assert_eq!(failed_wire["events"][0]["source_boot"], TEST_BOOT);
        assert_eq!(
            failed_wire["events"][0]["key"],
            running_wire["events"][0]["key"]
        );

        let mut denied = begin(2, AT + 3_000, "files.write", None, None);
        denied["decision"] = json!("deny");
        facts.audit.as_mut().unwrap().push(denied);
        let refused = project(&facts, Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);
        let event = refused
            .events
            .iter()
            .find(|event| event.id == 2)
            .expect("the denied call remains visible");
        assert_eq!(event.status, "refused");
        assert_eq!(refused.counts.refusals, 1);
    }

    #[test]
    fn workspace_projection_uses_natural_summaries_without_inventing_unknown_actions() {
        let mut facts = facts();
        facts.audit = Some(vec![
            begin(
                1,
                AT + 1_000,
                "browser.open",
                None,
                Some("url=https://example.test/docs"),
            ),
            begin(2, AT + 2_000, "browser.eval", None, None),
            begin(3, AT + 3_000, "terminal.write", None, None),
            begin(4, AT + 4_000, "mystery.tool", None, None),
        ]);

        let view = project(&facts, Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);
        let summary = |tool: &str| {
            view.events
                .iter()
                .find(|event| event.tool == tool)
                .map(|event| event.summary.as_str())
        };

        assert_eq!(
            summary("browser.open"),
            Some("Opened https://example.test/docs")
        );
        assert_eq!(summary("browser.eval"), Some("Operated a browser page"));
        assert_eq!(summary("terminal.write"), Some("Typed into a terminal"));
        assert_eq!(summary("mystery.tool"), Some("mystery.tool"));
    }

    #[test]
    fn workspace_projection_session_for_row_never_guesses_from_nonterminal_args() {
        let txns = vec![txn("txn-b", "session-b", "committed", AT)];
        let browser = begin(
            1,
            AT,
            "browser.open",
            Some("txn-b"),
            Some("url=https://example.test"),
        );
        let terminal = begin(
            2,
            AT,
            "terminal.write",
            None,
            Some("session=session-a command=echo-ready"),
        );
        let file = begin(
            3,
            AT,
            "files.write",
            None,
            Some("session=session-a path=/tmp/notes.txt"),
        );
        let declaration = begin(4, AT, "txn.begin", Some("txn-b"), None);

        assert_eq!(
            session_for_row(&browser, &txns).as_deref(),
            Some("session-b")
        );
        assert_eq!(
            session_for_row(&terminal, &txns).as_deref(),
            Some("session-a")
        );
        assert_eq!(session_for_row(&file, &txns), None);
        assert_eq!(session_for_row(&declaration, &txns), None);

        assert_eq!(
            activity_contract::session_for_row(&browser, &txns).as_deref(),
            Some("session-b")
        );
    }

    #[test]
    fn workspace_projection_browser_open_consumes_real_audit_url_summary() {
        let args = json!({
            "url": "https://user:password@example.test/docs?token=secret#fragment"
        });
        let audit_summary =
            crate::mcp::summarize_args("browser.open", args.as_object().expect("object"))
                .expect("the real audit producer summarizes a Browser URL");
        assert_eq!(audit_summary, "url=https://example.test/docs");

        let mut facts = facts();
        facts.audit = Some(vec![begin(
            1,
            AT + 1_000,
            "browser.open",
            None,
            Some(&audit_summary),
        )]);
        let view = project(&facts, Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);

        assert_eq!(view.events.len(), 1);
        assert_eq!(view.events[0].summary, "Opened https://example.test/docs");
        assert_eq!(view.events[0].args, "url=https://example.test/docs");
    }

    #[test]
    fn workspace_projection_unreadable_audit_is_not_an_empty_audit() {
        let mut facts = facts();
        facts.audit = None;
        let unreadable = project(&facts, Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);
        assert!(unreadable.audit_unreadable);
        assert!(unreadable.events.is_empty());

        facts.audit = Some(Vec::new());
        let empty = project(&facts, Some("machine"), WORKSPACE_EVENTS, TEST_BOOT);
        assert!(!empty.audit_unreadable);
        assert!(empty.events.is_empty());
    }

    #[test]
    fn workspace_projection_unknown_session_is_explicitly_missing() {
        let mut facts = facts();
        facts.sessions = vec![session("session-a", true, Some(AT))];
        facts.audit = Some(vec![begin(1, AT, "files.write", None, None)]);

        let view = project(&facts, Some("session-missing"), WORKSPACE_EVENTS, TEST_BOOT);

        assert!(view.missing_session);
        assert!(!view.machine_work);
        assert_eq!(view.selected_session, None);
        assert!(view.events.is_empty());
        assert_eq!(view.counts, WorkspaceCounts::default());
        assert_eq!(serde_json::to_value(&view).unwrap()["schema_version"], 1);
    }

    /// **THE BOUNDED EVENT LIST SAYS IT CONTINUES.** `max-height:36rem; overflow:auto` really did
    /// scroll, but Chrome's overlay scrollbars draw nothing at rest, so the screenshot showed a row
    /// cut in half at the card edge with no cue that earlier activity existed. The list keeps the
    /// bounded scroll region, and a wrapper paints a measured bottom fade while more activity exists
    /// plus a thin painted scrollbar for pointer users: the cut is visibly "more below", not "broken".
    /// The fade must be a wrapper overlay, never a background on the list (a text ancestor): the
    /// contrast audit fails closed on unsupported paint, so an overlaid gradient would make every
    /// event row unmeasurable.
    #[test]
    fn the_bounded_event_list_shows_that_more_activity_continues() {
        let list = rule(".workspace-event-list");
        assert!(
            list.contains("max-height:36rem") && list.contains("overflow:auto"),
            "the bounded region stays bounded and scrollable: {list}"
        );
        assert!(
            !list.contains("background"),
            "no background paint lands on a text ancestor: {list}"
        );
        assert!(
            list.contains("scrollbar-width:thin")
                && list.contains("scrollbar-color:var(--line-strong) transparent"),
            "pointers get a visible thin scrollbar: {list}"
        );
        let thumb = rule(".workspace-event-list::-webkit-scrollbar-thumb");
        assert!(
            thumb.contains("background: var(--line-strong)"),
            "the WebKit scrollbar is painted, not left to the overlay default: {thumb}"
        );
        let scroll = rule(".workspace-event-scroll");
        assert!(
            scroll.contains("position:relative"),
            "the wrapper positions the fade: {scroll}"
        );
        let fade = rule(".workspace-event-scroll::after");
        assert!(
            fade.contains("pointer-events:none") && fade.contains("opacity:0"),
            "the fade is an inert overlay that starts hidden: {fade}"
        );
        assert!(
            WORKSPACE_COMPONENTS.contains(
                ".workspace-event-scroll[data-scrollable=\"true\"]::after { opacity:1; }"
            ),
            "the live layer switches the fade on only when more activity exists"
        );

        let mut facts = facts();
        facts.sessions = vec![session("session-a", true, Some(AT))];
        facts.audit = Some(vec![
            begin(1, AT, "terminal.create", None, Some("session=session-a")),
            end(1, AT + 1_000, true, "opened"),
        ]);
        let html = panel::page(&facts, None, TEST_BOOT).into_string();
        assert!(
            html.contains(
                r#"<div class="workspace-event-scroll"><ol class="workspace-event-list""#
            ),
            "the server-rendered list is already inside its scroll wrapper"
        );
    }

    /// **THE CLIPPED EVENT LIST IS A NAMED KEYBOARD REGION AND THE BOUNDS NOTE EXPLAINS IT.**
    /// Above 900px the list scrolls inside 36rem. Every row's native `<summary>Evidence</summary>` is
    /// focusable, so Tab already reached clipped rows one toggle at a time and the focused row
    /// scrolled into view; what the region lacked was a direct stop of its own — no
    /// PageDown/Home/End scrolling of the list as a whole, no name and no description, so a keyboard
    /// user had to walk every row's toggle and an assistive-technology user was not told what the
    /// region is or that its window is audit-bounded (clipped rows were always in the accessibility
    /// tree, so nothing was hidden — only unnamed). The server names the list ("AI
    /// activity events") at every width and, while the audit window is bounded, points it at the
    /// bounds note that says what is missing, so tabbing to the region announces what it is and why
    /// it is clipped.
    ///
    /// The server never renders `tabindex`: at 900px and below the stylesheet drops the max-height,
    /// so a server-rendered Tab stop would be a dead stop in the narrow layout. The live layer
    /// measures actual clipping and adds the Tab stop only while it clips (Node test and the
    /// real-Chrome keyboard interaction cover that measurement); the region still inherits the
    /// panel's universal `:focus-visible` outline, which this sheet must not suppress.
    #[test]
    fn the_clipped_event_list_is_a_named_keyboard_region_with_its_bounds_note() {
        let list = rule(".workspace-event-list");
        assert!(
            !list.contains("outline"),
            "the sheet leaves the universal focus ring untouched: {list}"
        );
        assert!(
            WORKSPACE_COMPONENTS.contains(".workspace-event-list { max-height:none; }"),
            "below 900px the list is unbounded, so measurement can never find a clip there"
        );

        let mut named_facts = facts();
        named_facts.audit = Some(vec![begin(1, AT, "files.write", None, None)]);
        let html = panel::page(&named_facts, None, TEST_BOOT).into_string();
        assert!(
            html.contains(
                r#"<ol class="workspace-event-list" id="workspace-event-list" aria-label="AI activity events">"#
            ),
            "the event list is named at every width"
        );
        let list_tag = &html[html
            .find(r#"<ol class="workspace-event-list""#)
            .expect("the event list renders")..];
        let list_tag = &list_tag[..list_tag.find('>').expect("the list tag closes")];
        assert!(
            !list_tag.contains("tabindex"),
            "the server cannot know this viewport's clipping, so it never renders a Tab stop: {list_tag}"
        );
        assert!(
            !html.contains(r#"aria-describedby="workspace-bounded""#),
            "an unbounded window has no bounds note to point at"
        );

        // A bounded audit window renders the note and describes the region with it. The wording now
        // states both the rendered page and the window-wide count, which also explains the clip.
        let mut bounded_facts = facts();
        let mut audit = Vec::new();
        for id in 1..=55u64 {
            audit.push(begin(id, AT + id * 1_000, "files.write", None, None));
        }
        bounded_facts.audit = Some(audit);
        bounded_facts.audit_truncated = true;
        let html = panel::page(&bounded_facts, None, TEST_BOOT).into_string();
        assert!(
            html.contains(
                r#"<ol class="workspace-event-list" id="workspace-event-list" aria-label="AI activity events" aria-describedby="workspace-bounded">"#
            ),
            "a clipped window's region is described by its bounds note"
        );
        assert!(
            html.contains("Newest 50 of 55 calls in this window."),
            "the described note is the readable explanation of the clip"
        );
        assert!(
            html.contains(r#"title="The newest 200 lines; older lines are not shown.""#),
            "the audit-tail cut remains available on the described note"
        );
    }

    /// **OPERATIONS IS A REAL FOURTH TAB, AND THE NARROW STRIP IS ONE SCROLLABLE ROW.** The shared
    /// component's old 2×2 fallback is replaced by the panel's V2 rule: all four tabs stay in a
    /// single row that scrolls in place rather than wrapping into a ragged block.
    #[test]
    fn the_operations_tab_stays_in_one_narrow_row() {
        let html = panel::page(&facts(), None, TEST_BOOT).into_string();
        for (view, id) in [
            ("files", "id=\"files-breadcrumbs\""),
            ("operations", "id=\"ops-list\""),
        ] {
            assert!(
                html.contains(&format!("data-view=\"{view}\"")),
                "{view} joins the live tab state"
            );
            assert!(html.contains(id), "{id} is rendered");
        }
        assert!(html.contains("id=\"ops-status\""));
        assert!(html.contains("id=\"ops-tab\""));
        assert!(html.contains("id=\"files-status\""));
        assert!(html.contains("data-state=\"loading\" tabindex=\"-1\""));
        assert!(html.contains("id=\"files-retry\""));
        // The bounded preview shell is present but closed until a successful answer; file content
        // lives in a <pre> so the semantic gate never names it.
        for id in [
            "id=\"files-preview-pane\"",
            "id=\"files-preview-status\"",
            "id=\"files-preview-text\"",
            "id=\"files-preview-close\"",
        ] {
            assert!(html.contains(id), "{id} is rendered in the Files pane");
        }
        assert!(html.contains("Loading workspace preview…"));
        assert!(html.contains("<pre id=\"files-preview-text\""));
        assert!(html.contains("aria-label=\"Workspace preview text\""));
        assert!(WORKSPACE_COMPONENTS
            .contains(".files-preview-text { box-sizing:border-box; display:block; min-width:0;"));
        assert!(WORKSPACE_COMPONENTS.contains("white-space:pre-wrap; overflow-wrap:anywhere;"));
        assert!(WORKSPACE_COMPONENTS.contains(
            ".files-row { display:grid; grid-template-columns:minmax(0, 1fr) auto auto auto;"
        ));
        assert!(!html.contains("available in a later stage"));
        let strip = rule("#live-tabs");
        assert!(
            strip.contains("display:flex"),
            "the wide strip stays a flex row: {strip}"
        );
        // The shared component still carries the pre-V2 two-cell fallback for any other consumer;
        // the panel's V2 sheet replaces it with one scrollable row, never a 2x2 block.
        let v2 = crate::panel::MACOS_V2;
        assert!(
            v2.contains("#live-tabs { display:flex; flex-wrap:nowrap; overflow-x:auto;"),
            "the V2 narrow strip is one scrollable row: {v2}"
        );
        assert!(
            !v2.contains("grid-template-columns:repeat(2,minmax(0,1fr))"),
            "V2 does not reintroduce a two-column tab block: {v2}"
        );
        assert!(
            !WORKSPACE_COMPONENTS.contains("#files-tab { grid-column:1 / -1;"),
            "no tab spans the narrow strip any more"
        );
        assert!(
            WORKSPACE_COMPONENTS
                .contains(".ops-row { grid-template-columns:auto minmax(0, 1fr); }"),
            "operation rows lose the third column below 600px"
        );
    }

    /// **A DIFF CONTROL BELONGS TO A WRITE, NEVER A READ.** The Files pane's diff is offered per
    /// `files.write` row: exactly one bounded button names the write's normalized relative path and
    /// its own session, a `files.read` row gets no diff at all, and one shared pane starts closed with
    /// an empty `<pre>` so no diff content enters the semantic tree before a fetch paints it.
    #[test]
    fn the_diff_control_is_rendered_only_on_write_rows_and_starts_closed() {
        let mut facts = facts();
        facts.sessions = vec![session("session-a", true, Some(AT))];
        facts.txns = vec![txn("txn-w", "session-a", "working", AT)];
        facts.audit = Some(vec![
            begin(
                1,
                AT,
                "files.write",
                Some("txn-w"),
                Some("path=./notes/today.txt"),
            ),
            begin(
                2,
                AT + 1_000,
                "files.read",
                Some("txn-w"),
                Some("path=./notes/secret.txt"),
            ),
        ]);
        let html = panel::page(&facts, Some("session-a"), TEST_BOOT).into_string();

        // Exactly one diff button, and it names the WRITE row's normalized path and session. The
        // read row's path must not appear on any diff control.
        let buttons: Vec<&str> = html
            .match_indices(r#"class="files-diff-button""#)
            .map(|(at, _)| {
                let open = html[..at].rfind('<').expect("the button tag opens");
                let body_end = html[at..]
                    .find("</button>")
                    .expect("the button body closes")
                    + at
                    + "</button>".len();
                &html[open..body_end]
            })
            .collect();
        assert_eq!(
            buttons.len(),
            2,
            "the write row and the Files tool each carry a diff control: {html}"
        );
        assert!(
            buttons
                .iter()
                .any(|button| button.contains(r#"id="file-diff""#)
                    && button.contains(r#"data-path=""#)
                    || button.contains("data-path=")),
            "the Files trigger is keyboard reachable with a bounded path: {html}"
        );
        let button = buttons[1];
        assert!(
            button.contains(r#"id="file-diff""#),
            "the Files trigger owns the single id: {button}"
        );
        assert!(
            button.contains(r#"data-path="notes/today.txt""#),
            "the normalized relative write path: {button}"
        );
        assert!(
            button.contains(r#"data-session="session-a""#),
            "the writing row's own session: {button}"
        );
        assert!(
            button.contains("Show what changed"),
            "the readable action label: {button}"
        );
        assert!(
            !html.contains(r#"data-path="notes/secret.txt""#),
            "a read row never names a diff"
        );

        // One shared pane, closed until a successful fetch paints it; content lives only in a <pre>.
        for needle in [
            r#"id="file-diff-pane""#,
            r#"id="file-diff-status""#,
            r#"id="file-diff-close""#,
            r#"id="file-diff-text""#,
        ] {
            assert!(
                html.contains(needle),
                "{needle} is rendered in the Files pane"
            );
        }
        assert!(
            html.contains(r#"id="file-diff-pane" class="files-diff" hidden"#),
            "one shared pane starts closed"
        );
        assert!(
            html.contains(r#"id="file-diff-status" class="files-diff-status" role="status" aria-live="polite" data-state="loading""#),
            "the status is a polite live region that starts loading"
        );
        assert!(
            html.contains(r#"id="file-diff-close" class="files-diff-close" type="button" hidden"#),
            "close starts hidden with the pane"
        );
        assert!(
            html.contains(r#"<pre id="file-diff-text" class="files-diff-text" tabindex="0" aria-label="Workspace diff text"></pre>"#),
            "the shared pre starts empty"
        );

        // The path is HTML-escaped in the emitted attribute, never raw markup.
        // `self::` reaches the module helper; the local `facts` binding above shadows the bare name.
        let mut escaped_facts = self::facts();
        escaped_facts.txns = vec![txn("txn-e", "s", "working", AT)];
        escaped_facts.audit = Some(vec![begin(
            3,
            AT,
            "files.write",
            Some("txn-e"),
            Some("path=./notes/a&b.txt"),
        )]);
        let escaped_html = panel::page(&escaped_facts, Some("s"), TEST_BOOT).into_string();
        assert!(
            escaped_html.contains(r#"data-path="notes/a&amp;b.txt""#),
            "the path is HTML-escaped in data-path: {escaped_html}"
        );
        assert!(
            !escaped_html.contains(r#"data-path="notes/a&b.txt""#),
            "the raw path never reaches the attribute"
        );

        // The diff region shares the preview's bounded, wrapping no-overflow rule set, and its text
        // box uses the same tokens so no diff line can create horizontal overflow at 390/1280/1440.
        let bounded = rule(".files-preview, .files-diff");
        assert!(
            bounded.contains("min-width:0"),
            "the diff pane joins the preview's no-overflow containment: {bounded}"
        );
        let diff_text = rule(".files-diff-text");
        assert!(
            diff_text.contains("box-sizing:border-box; display:block; min-width:0;")
                && diff_text.contains("overflow:auto")
                && diff_text.contains("white-space:pre-wrap; overflow-wrap:anywhere;"),
            "diff text wraps and scrolls like preview text: {diff_text}"
        );
    }

    /// **A REAL WRITE SUMMARY RENDERS THE DIFF CONTROL.** The fixtures above hand-write `path=`,
    /// which cannot catch a change in what `summarize_args` actually records. This test starts from
    /// the argument map the MCP call receives and feeds its real audit summary into the panel.
    #[test]
    fn a_real_files_write_summary_renders_the_diff_control() {
        let args = serde_json::json!({
            "path": "src/app.rs",
            "content": "fn main() { println!(\"hello\"); }",
            "encoding": "utf8",
        });
        let summary = crate::mcp::summarize_args("files.write", args.as_object().expect("object"))
            .expect("a real write records its path");
        assert_eq!(summary, "path=src/app.rs");

        let mut facts = facts();
        facts.sessions = vec![session("session-a", true, Some(AT))];
        facts.txns = vec![txn("txn-w", "session-a", "working", AT)];
        facts.audit = Some(vec![begin(
            1,
            AT,
            "files.write",
            Some("txn-w"),
            Some(&summary),
        )]);
        let html = panel::page(&facts, Some("session-a"), TEST_BOOT).into_string();
        assert!(
            html.contains(r#"class="files-diff-button""#)
                && html.contains(r#"data-path="src/app.rs""#),
            "the summary the audit really stores must render the write's diff button: {html}"
        );
    }

    /// **A MANUAL EDIT THAT STOPS THE ADDRESS TRACKING THE SELECTED TAB IS ANNOUNCED.** The guard
    /// keeps operator input authoritative, but nothing told an assistive-technology user that the
    /// field had stopped following the selection. The hint is an empty ARIA live region described by
    /// the input and filled only while an edit is pending; it is clipped rather than displayed, so an
    /// untouched field has no decoration and no layout moves at any width.
    #[test]
    fn the_browser_address_edit_cue_is_announced_without_layout_noise() {
        let hint_rule = rule(".browser-address-hint");
        assert!(
            hint_rule.contains("position:absolute")
                && hint_rule.contains("width:1px")
                && hint_rule.contains("clip-path:inset(50%)"),
            "the hint takes no layout space and is clipped from sight: {hint_rule}"
        );
        // A clipped box is still a live region; `display:none` / `visibility:hidden` would silently
        // remove it from the accessibility tree, so the style must never use them.
        assert!(
            !hint_rule.contains("display:none") && !hint_rule.contains("visibility:hidden"),
            "the cue must stay in the accessibility tree, not be hidden from assistive technology: {hint_rule}"
        );

        let html = panel::page(&facts(), None, TEST_BOOT).into_string();
        assert!(
            html.contains(r#"aria-describedby="browser-address-hint""#),
            "the Address input is described by the hint"
        );
        // Attributes are asserted as a set, independent of the order the renderer emits them.
        let id_at = html
            .find(r#"id="browser-address-hint""#)
            .expect("the Address cue is rendered as an element with its id");
        let open = html[..id_at]
            .rfind('<')
            .expect("the Address cue id belongs to an opening tag");
        let close = html[id_at..]
            .find('>')
            .expect("the Address cue opening tag closes")
            + id_at;
        let tag = &html[open..=close];
        for attribute in [
            r#"id="browser-address-hint""#,
            r#"class="browser-address-hint""#,
            r#"aria-live="polite""#,
        ] {
            assert!(
                tag.contains(attribute),
                "the Address cue keeps {attribute} regardless of attribute order: {tag}"
            );
        }
        assert!(
            !tag.contains("hidden"),
            "the cue must stay perceivable to assistive technology, not carry hidden: {tag}"
        );
        // Clipped, not removed: the opening tag is immediately followed by the closing tag and the
        // server never renders pending-edit copy without an operator edit.
        assert!(
            html[close + 1..].starts_with("</span>"),
            "the Address cue ships empty, so an untouched field is silent: {tag}"
        );
        assert!(
            !html.contains("Address edited;"),
            "the server never renders pending-edit copy without an operator edit"
        );
    }

    #[test]
    fn disabled_end_work_session_uses_the_measured_disabled_pair() {
        let end = rule("#session-end:disabled");
        assert!(end.contains("color:var(--disabled-fg)"), "{end}");
        assert!(end.contains("background:var(--disabled-bg)"), "{end}");
    }

    /// One rule by its exact opening selector, out of this surface's component sheet.
    fn rule(selector: &str) -> String {
        let needle = format!("{selector} {{");
        let at = WORKSPACE_COMPONENTS
            .find(&needle)
            .unwrap_or_else(|| panic!("the sheet styles {selector}"));
        let open = at + needle.len() - 1;
        let close = WORKSPACE_COMPONENTS[open..]
            .find('}')
            .expect("the rule closes")
            + open;
        WORKSPACE_COMPONENTS[at..=close].to_owned()
    }
}

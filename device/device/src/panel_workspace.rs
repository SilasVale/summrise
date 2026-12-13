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
mod tests;

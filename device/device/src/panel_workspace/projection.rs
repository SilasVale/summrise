//! The workspace projection: the panel-facts adapter, the workspace DTOs and their mapping
//! onto the activity contract.
//!
//! Split out of `panel_workspace.rs` (task-176, first cluster). Every item keeps its
//! `panel_workspace::` path through the parent's `pub(crate) use projection::*;`.

use crate::activity_contract::{
    self, AuditLineV1, SessionFactsV1, TimeFormatter, TxnFactV1, WorkspaceFactsV1, WorkspaceQueryV1,
};
use crate::panel;
use crate::panel::PanelFacts;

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
pub(crate) fn workspace_facts(
    facts: &PanelFacts,
    source_boot: &str,
    now_ms: u64,
) -> WorkspaceFactsV1 {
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

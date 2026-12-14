//! The profile adapters and the tool vocabulary they share.
//!
//! Extracted from the parent `activity_contract` module; the parent re-exports the
//! adapters, so every existing path is unchanged.

use super::{
    ActivityRowV1, CallStatus, CanonicalActivityRecordV1, ResourceGroup, TimeFormatter,
    WorkspaceEventV1,
};

/// A device profile adapter cannot invent a numeric identity for a non-device record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ActivityAdapterError {
    MissingCallId,
}

/// Workspace wire adaptation: canonical Browser and refusal semantics are retained.
pub(crate) struct WorkspaceProfileAdapter;

impl WorkspaceProfileAdapter {
    pub(crate) fn adapt(
        record: &CanonicalActivityRecordV1,
        time: &dyn TimeFormatter,
    ) -> Result<WorkspaceEventV1, ActivityAdapterError> {
        let event = &record.event;
        let call_id = event.call_id.ok_or(ActivityAdapterError::MissingCallId)?;
        Ok(WorkspaceEventV1 {
            id: call_id,
            at_ms: event.at_ms,
            time: time.time(event.at_ms).unwrap_or_default(),
            tool: event.tool.clone(),
            group: event.group,
            summary: event.summary.clone(),
            status: event.status,
            session: event.session.clone(),
            txn: event.txn.clone(),
            args: record.args.clone(),
            outcome: record.outcome.clone(),
            source_boot: event.source_boot.clone(),
            key: event.key.clone(),
        })
    }
}

/// Activity wire adaptation: Browser becomes `other`; an ended refusal becomes `failed`.
pub(crate) struct ActivityProfileAdapter;

impl ActivityProfileAdapter {
    pub(crate) fn adapt(
        record: &CanonicalActivityRecordV1,
        time: &dyn TimeFormatter,
    ) -> Result<ActivityRowV1, ActivityAdapterError> {
        let event = &record.event;
        let call_id = event.call_id.ok_or(ActivityAdapterError::MissingCallId)?;
        let running = event.end_seq.is_none() && event.ended_at_ms.is_none();
        let status = if running {
            "running"
        } else if event.status == CallStatus::Ok {
            "ok"
        } else {
            "failed"
        };
        let failed = status == "failed";
        Ok(ActivityRowV1 {
            id: call_id,
            seq: event.source_seq,
            end_seq: event.end_seq,
            at_ms: event.at_ms,
            time: time.time(event.at_ms).unwrap_or_default(),
            started: record.started.clone(),
            duration_ms: record.duration_ms,
            running,
            tool: event.tool.clone(),
            verb: tool_verb(&event.tool).to_owned(),
            group: if event.group == ResourceGroup::Browser {
                "other".to_owned()
            } else {
                event.group.as_str().to_owned()
            },
            decision: record.decision.clone().unwrap_or_default(),
            status: status.to_owned(),
            failed,
            caller: record.transport.clone().unwrap_or_default(),
            args: record.args.clone(),
            outcome: record.outcome.clone(),
            error: record.error_kind.clone().unwrap_or_default(),
            run_id: record.run_id.clone().unwrap_or_default(),
            session: activity_session(&event.tool, &record.args),
            turn: false,
            turn_label: String::new(),
        })
    }
}

pub(crate) fn activity_session(tool: &str, args: &str) -> String {
    if tool.starts_with("terminal.") {
        args.strip_prefix("session=").unwrap_or("").to_owned()
    } else {
        String::new()
    }
}

pub(crate) fn tool_verb(tool: &str) -> &'static str {
    match tool {
        "runs.exec" => "run a command",
        "runs.get" => "read a run",
        "runs.list" => "list runs",
        "runs.status" => "check a run's status",
        "terminal.open" | "terminal.create" => "open a terminal",
        "terminal.write" => "type into a terminal",
        "terminal.read" => "read a terminal",
        "terminal.close" => "close a terminal",
        "files.read" => "read a file",
        "files.write" => "write a file",
        "files.list" => "list files",
        "screen.capture" => "look at the screen",
        "state.get" => "read device state",
        "browser.open" => "open a browser",
        "browser.navigate" => "navigate a browser",
        "monitor.add" => "watch an endpoint",
        "monitor.list" => "list watches",
        "monitor.probe" => "probe an endpoint",
        "monitor.remove" => "stop watching an endpoint",
        "monitor.status" => "read a watch's status",
        "forward.add" => "add a forward rule",
        "forward.remove" => "remove a forward rule",
        "forward.list" => "list forward rules",
        _ => "",
    }
}

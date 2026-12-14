//! The workspace projection: the selected Session, the bounded event page and its counts.
//!
//! Extracted from the parent `activity_contract` module; the parent re-exports
//! `project`, so every existing path is unchanged.

use std::collections::BTreeMap;

use super::{
    call_pairs, call_status, event_summary, is_polling_read, select_session, session_for_row,
    ResourceGroup, TimeFormatter, TxnFactV1, WorkspaceCountsV1, WorkspaceEventV1, WorkspaceFactsV1,
    WorkspaceQueryV1, WorkspaceSessionV1, WorkspaceViewV1, WORKSPACE_EVENTS,
};

/// Project the bounded audit tail into the selected Session or Machine work.
///
/// Counts describe the whole filtered window. Only the returned event page is capped, and the
/// audit's own cut remains visible even when this filter has fewer than fifty events.
pub(crate) fn project(
    facts: &WorkspaceFactsV1,
    query: &WorkspaceQueryV1,
    time: &dyn TimeFormatter,
) -> WorkspaceViewV1 {
    let sessions = workspace_sessions(facts);
    let selected_session = (query.requested_session.as_deref() != Some("machine"))
        .then(|| {
            select_session(
                &facts.sessions,
                &facts.txns,
                query.requested_session.as_deref(),
            )
        })
        .flatten();
    let machine_work = query.requested_session.as_deref() == Some("machine")
        || (query.requested_session.is_none() && selected_session.is_none());
    let missing_session = query.requested_session.is_some()
        && query.requested_session.as_deref() != Some("machine")
        && selected_session.is_none();

    let mut events = if missing_session {
        Vec::new()
    } else {
        workspace_events(facts, selected_session.as_deref(), machine_work, time)
    };
    let mut counts = WorkspaceCountsV1::default();
    for event in &events {
        counts.add(event);
    }
    let cap = query.limit.min(WORKSPACE_EVENTS);
    let truncated = facts.audit_truncated || events.len() > cap;
    events.truncate(cap);

    WorkspaceViewV1 {
        schema_version: 1,
        selected_session,
        machine_work,
        missing_session,
        audit_unreadable: facts.audit.is_none(),
        sessions,
        events,
        counts,
        truncated,
    }
}

fn workspace_sessions(facts: &WorkspaceFactsV1) -> Vec<WorkspaceSessionV1> {
    let mut sessions: BTreeMap<String, WorkspaceSessionV1> = BTreeMap::new();
    let mut working: BTreeMap<&str, &TxnFactV1> = BTreeMap::new();
    for txn in facts.txns.iter().filter(|txn| txn.state == "working") {
        let Some(id) = txn.session.as_deref().filter(|id| !id.is_empty()) else {
            continue;
        };
        if working
            .get(id)
            .is_none_or(|current| txn.started_at_ms > current.started_at_ms)
        {
            working.insert(id, txn);
        }
    }
    for live in &facts.sessions {
        let started_at_ms = facts
            .txns
            .iter()
            .filter(|txn| txn.session.as_deref() == Some(live.id.as_str()))
            .map(|txn| txn.started_at_ms)
            .min()
            .or(live.last_call_at_ms)
            .unwrap_or(0);
        let state = if live.open_txn.is_some() {
            "working"
        } else if !live.alive {
            "closed"
        } else if live.last_call.is_some() || live.last_call_at_ms.is_some() {
            "idle"
        } else {
            "created"
        };
        sessions.insert(
            live.id.clone(),
            WorkspaceSessionV1 {
                id: live.id.clone(),
                kind: live.kind.clone(),
                shell: live.shell.clone(),
                holder: live.holder.clone(),
                goal: live.goal.clone(),
                goal_by: live.goal_by.clone(),
                state: state.to_owned(),
                open_txn: live.open_txn.clone(),
                open_purpose: live.open_purpose.clone(),
                last_call: live.last_call.clone(),
                last_call_at_ms: live.last_call_at_ms,
                alive: live.alive,
                started_at_ms,
            },
        );
    }
    for txn in &facts.txns {
        let Some(id) = txn.session.as_deref().filter(|id| !id.is_empty()) else {
            continue;
        };
        let recorded_only = !sessions.contains_key(id);
        let session = sessions
            .entry(id.to_owned())
            .or_insert_with(|| WorkspaceSessionV1 {
                id: id.to_owned(),
                kind: String::new(),
                shell: String::new(),
                holder: txn.author.clone(),
                goal: None,
                goal_by: None,
                state: "closed".to_owned(),
                open_txn: None,
                open_purpose: None,
                last_call: None,
                last_call_at_ms: None,
                alive: false,
                started_at_ms: txn.started_at_ms,
            });
        session.started_at_ms = session.started_at_ms.min(txn.started_at_ms);
        if recorded_only {
            if let Some(open) = working.get(id) {
                session.state = "working".to_owned();
                session.open_txn = Some(open.id.clone());
                session.open_purpose = Some(open.purpose.clone());
            }
        }
    }
    let mut work_txns: BTreeMap<&str, Vec<&TxnFactV1>> = BTreeMap::new();
    for txn in &facts.txns {
        if let Some(id) = txn.work_session.as_deref().filter(|id| !id.is_empty()) {
            work_txns.entry(id).or_default().push(txn);
        }
    }
    for (id, records) in work_txns {
        if sessions.contains_key(id) {
            continue;
        }
        let holder = records
            .iter()
            .max_by(|left, right| {
                left.started_at_ms
                    .cmp(&right.started_at_ms)
                    .then_with(|| left.id.cmp(&right.id))
            })
            .map(|txn| txn.author.clone())
            .unwrap_or_default();
        let open = records
            .iter()
            .filter(|txn| txn.state == "working")
            .max_by(|left, right| {
                left.started_at_ms
                    .cmp(&right.started_at_ms)
                    .then_with(|| left.id.cmp(&right.id))
            });
        let started_at_ms = records
            .iter()
            .map(|txn| txn.started_at_ms)
            .min()
            .unwrap_or(0);
        sessions.insert(
            id.to_owned(),
            WorkspaceSessionV1 {
                id: id.to_owned(),
                kind: "work".to_owned(),
                shell: String::new(),
                holder,
                goal: open.map(|txn| txn.purpose.clone()),
                goal_by: open.map(|txn| txn.author.clone()),
                state: if open.is_some() { "working" } else { "closed" }.to_owned(),
                open_txn: open.map(|txn| txn.id.clone()),
                open_purpose: open.map(|txn| txn.purpose.clone()),
                last_call: None,
                last_call_at_ms: None,
                alive: false,
                started_at_ms,
            },
        );
    }
    let mut sessions: Vec<WorkspaceSessionV1> = sessions.into_values().collect();
    sessions.sort_by(|left, right| {
        right
            .started_at_ms
            .cmp(&left.started_at_ms)
            .then_with(|| right.id.cmp(&left.id))
    });
    sessions
}

fn workspace_events(
    facts: &WorkspaceFactsV1,
    selected_session: Option<&str>,
    machine_work: bool,
    time: &dyn TimeFormatter,
) -> Vec<WorkspaceEventV1> {
    let Some(audit) = facts.audit.as_deref() else {
        return Vec::new();
    };
    let mut events = Vec::new();
    for (index, (begin, end)) in call_pairs(audit).into_iter().enumerate() {
        let Some(tool) = begin.tool.as_deref().filter(|tool| !tool.is_empty()) else {
            continue;
        };
        if is_polling_read(tool) {
            continue;
        }
        let session = session_for_row(begin, &facts.txns);
        if machine_work {
            if session.is_some() {
                continue;
            }
        } else if session.as_deref() != selected_session {
            continue;
        }
        let at_ms = begin.ts_ms;
        let txn = begin
            .txn
            .as_deref()
            .or_else(|| end.and_then(|end| end.txn.as_deref()))
            .filter(|txn| !txn.is_empty())
            .map(str::to_owned);
        let args = begin.args.clone().unwrap_or_default();
        let source_boot = facts.source_boot.clone();
        events.push((
            at_ms,
            index,
            WorkspaceEventV1 {
                id: begin.id,
                at_ms,
                time: time.time(at_ms).unwrap_or_default(),
                tool: tool.to_owned(),
                group: ResourceGroup::from_tool(tool),
                summary: event_summary(tool, &args),
                status: call_status(
                    begin.decision.as_deref(),
                    end.is_some(),
                    end.and_then(|line| line.ok),
                ),
                session,
                txn,
                args,
                outcome: end.and_then(|end| end.outcome.clone()).unwrap_or_default(),
                key: format!("{source_boot}:{}", begin.id),
                source_boot,
            },
        ));
    }
    events.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| right.1.cmp(&left.1)));
    events.into_iter().map(|(_, _, event)| event).collect()
}

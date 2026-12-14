//! The session projection the panel pages read: live sessions with holder, goal and last call.
//!
//! [`session_facts`] joins the terminal registry, the working transactions and the bounded audit
//! tail into [`crate::panel::SessionFacts`] rows. The panel page and the panel reads call it; the
//! router in [`crate::http`] mounts their handlers.

use super::*;

/// The live sessions as the pages show them: the registry's holder and goal, the working
/// transaction, and the newest call the bounded record carries for that session.
pub(super) fn session_facts(
    app: &AppState,
    audit: Option<&[serde_json::Value]>,
    txns: &[panel::TxnFact],
) -> Vec<panel::SessionFacts> {
    app.terminal
        .list()
        .into_iter()
        .map(|session| {
            let id = session.id.as_str();
            let open = app
                .txns
                .working_on(&SessionRef::new(id))
                .and_then(|id| app.txns.get(&id));
            let last = audit.and_then(|lines| {
                lines.iter().rev().find_map(|line| {
                    let tool = line.get("tool").and_then(serde_json::Value::as_str)?;
                    if crate::panel_workspace::session_for_row(line, txns).as_deref() != Some(id) {
                        return None;
                    }
                    let at_ms = line
                        .get("ts_ms")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(0);
                    Some((tool.to_owned(), at_ms))
                })
            });
            panel::SessionFacts {
                kind: session.kind.as_str().to_owned(),
                shell: session.shell,
                id: id.to_owned(),
                holder: panel::holder_label(&session.holder),
                goal: session.goal.as_ref().map(|goal| goal.text().to_owned()),
                goal_by: session
                    .goal
                    .as_ref()
                    .map(|goal| panel::holder_label(goal.by())),
                open_txn: open.as_ref().map(|txn| txn.id().as_str().to_owned()),
                open_purpose: open.as_ref().map(|txn| txn.purpose().to_owned()),
                last_call: last.as_ref().map(|(tool, _)| tool.clone()),
                last_call_at_ms: last.as_ref().map(|(_, at_ms)| *at_ms),
                alive: session.alive,
            }
        })
        .collect()
}

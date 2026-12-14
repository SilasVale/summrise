//! Whether a panel-named session is known: live, working, or in the audit tail.
//!
//! [`panel_session_known`] answers for both session kinds, [`work_session_id`] recognises the
//! work-session spelling, and [`PANEL_TXN_ABORT_REASON`] is the sentence a panel abort records.
//! The doors that ask stay in [`crate::http`].

use super::*;

pub(super) fn work_session_id(id: &str) -> Option<WorkSessionId> {
    id.starts_with("work-").then(|| WorkSessionId::new(id))
}

pub(super) fn panel_session_known(app: &AppState, session: &str) -> bool {
    if let Some(work) = work_session_id(session) {
        if app.txns.working_on_work(&work).is_some() {
            return true;
        }
        return read_audit_tail(&app.data.join("events.jsonl"), panel::TIMELINE_LINES)
            .ok()
            .map(|tail| {
                let txns = txn_facts(app, Some(&tail.lines), now_ms().max(0) as u64);
                txns.iter()
                    .any(|txn| txn.work_session.as_deref() == Some(session))
            })
            .unwrap_or(false);
    }
    app.terminal
        .list()
        .iter()
        .any(|entry| entry.id.as_str() == session)
        || app
            .txns
            .working()
            .iter()
            .any(|txn| txn.session().is_some_and(|entry| entry.as_str() == session))
        || read_audit_tail(&app.data.join("events.jsonl"), panel::TIMELINE_LINES)
            .ok()
            .map(|tail| {
                let txns = txn_facts(app, Some(&tail.lines), now_ms().max(0) as u64);
                txns.iter()
                    .any(|txn| txn.session.as_deref() == Some(session))
            })
            .unwrap_or(false)
}

pub(super) const PANEL_TXN_ABORT_REASON: &str = "ended from the device panel";

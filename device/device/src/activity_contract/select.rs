//! Session selection: the precedence that picks the workspace's Session.
//!
//! Extracted from the parent `activity_contract` module; the parent re-exports
//! `select_session`, so every existing path is unchanged.

use super::{SessionFactsV1, TxnFactV1};

/// Preserve the existing Session-selection precedence exactly.
pub(crate) fn select_session(
    sessions: &[SessionFactsV1],
    txns: &[TxnFactV1],
    requested: Option<&str>,
) -> Option<String> {
    if let Some(id) = requested {
        return record_names_session(sessions, txns, id).then(|| id.to_owned());
    }
    if let Some(session) = newest_live_session(sessions, txns, true) {
        return Some(session.id.clone());
    }
    if let Some(session) = newest_live_session(sessions, txns, false) {
        return Some(session.id.clone());
    }
    txns.iter()
        .filter(|txn| txn.session.is_some() || txn.work_session.is_some())
        .max_by(|left, right| {
            left.started_at_ms
                .cmp(&right.started_at_ms)
                .then_with(|| left.id.cmp(&right.id))
        })
        .and_then(|txn| txn.session.clone().or_else(|| txn.work_session.clone()))
}

fn record_names_session(sessions: &[SessionFactsV1], txns: &[TxnFactV1], id: &str) -> bool {
    sessions.iter().any(|session| session.id == id)
        || txns.iter().any(|txn| {
            txn.session.as_deref() == Some(id) || txn.work_session.as_deref() == Some(id)
        })
}

fn newest_live_session<'a>(
    sessions: &'a [SessionFactsV1],
    txns: &[TxnFactV1],
    working_only: bool,
) -> Option<&'a SessionFactsV1> {
    sessions
        .iter()
        .filter(|session| session.alive)
        .filter(|session| !working_only || session.open_txn.is_some())
        .max_by(|left, right| {
            left.last_call_at_ms
                .unwrap_or(0)
                .cmp(&right.last_call_at_ms.unwrap_or(0))
                // A millisecond tie is not a reason to prefer a larger id: the Session whose open
                // transaction started later is the newer transaction-backed work (F09).
                .then_with(|| open_txn_started(txns, left).cmp(&open_txn_started(txns, right)))
                .then_with(|| left.id.cmp(&right.id))
        })
}

fn open_txn_started(txns: &[TxnFactV1], session: &SessionFactsV1) -> u64 {
    session
        .open_txn
        .as_deref()
        .and_then(|id| txns.iter().find(|txn| txn.id == id))
        .map(|txn| txn.started_at_ms)
        .unwrap_or(0)
}

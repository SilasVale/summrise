//! A transaction's receipt: the declaration the caller made, beside what the
//! device observed, and the wire spelling of an ending.
//!
//! Split from `txns.rs` by cluster. The registry builds these; the MCP lifecycle and
//! the console page render them.

use summrise_core::{Goal, Holder, SessionRef, Txn, TxnId, TxnState};

/// One transaction's receipt: the declaration the caller made, beside what the device observed.
///
/// `goal_at_end` is `None` when the session's goal did not change, so the receipt does not restate
/// it; `Some(None)` is an explicit clear (JSON `null`), because "cleared" is a change the receipt
/// must name. There is no declared-outcome field: `state` is `Committed` or `Aborted`, and a
/// failure is the device's `observed.failures`, not a word the caller asks us to write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Receipt {
    pub(crate) txn: TxnId,
    pub(crate) session: Option<SessionRef>,
    pub(crate) purpose: String,
    pub(crate) by: Holder,
    pub(crate) state: TxnState,
    pub(crate) reason: Option<String>,
    pub(crate) started_at_ms: i64,
    pub(crate) ended_at_ms: i64,
    pub(crate) calls: u64,
    pub(crate) failures: u64,
    pub(crate) refusals: u64,
    pub(crate) duration_ms: u64,
    pub(crate) goal_at_start: Option<Goal>,
    pub(crate) goal_at_end: Option<Option<Goal>>,
}

impl Receipt {
    pub(super) fn of(txn: &Txn, goal_at_end: Option<Option<Goal>>) -> Receipt {
        let ended_at_ms = txn.ended_at_ms().unwrap_or(txn.started_at_ms());
        Receipt {
            txn: txn.id().clone(),
            session: txn.session().cloned(),
            purpose: txn.purpose().to_owned(),
            by: txn.by().clone(),
            state: txn.state(),
            reason: txn.reason().map(str::to_owned),
            started_at_ms: txn.started_at_ms(),
            ended_at_ms,
            calls: txn.calls(),
            failures: txn.failures(),
            refusals: txn.refusals(),
            duration_ms: ended_at_ms.saturating_sub(txn.started_at_ms()) as u64,
            goal_at_start: txn.goal_at_start().cloned(),
            goal_at_end,
        }
    }

    /// The receipt as the wire answers it. The field names are the contract's, and `goal_at_end`
    /// is omitted unless the goal changed (a clear is an explicit `null`).
    pub(crate) fn to_json(&self) -> serde_json::Value {
        let mut body = serde_json::json!({
            "txn": self.txn.as_str(),
            "session": self.session.as_ref().map(SessionRef::as_str),
            "purpose": self.purpose,
            "by": crate::capabilities::terminal::holder_json(&self.by),
            "state": state_name(self.state),
            "reason": self.reason,
            "started_at_ms": self.started_at_ms,
            "ended_at_ms": self.ended_at_ms,
            "observed": {
                "calls": self.calls,
                "failures": self.failures,
                "refusals": self.refusals,
                "duration_ms": self.duration_ms,
            },
            "goal_at_start": self.goal_at_start.as_ref().map(crate::capabilities::terminal::goal_json),
        });
        if let Some(goal) = &self.goal_at_end {
            body["goal_at_end"] = goal
                .as_ref()
                .map(crate::capabilities::terminal::goal_json)
                .unwrap_or(serde_json::Value::Null);
        }
        body
    }
}

/// The wire spelling of an ending: `committed` or `aborted` (`working` is never a receipt).
pub(crate) fn state_name(state: TxnState) -> &'static str {
    match state {
        TxnState::Working => "working",
        TxnState::Committed => "committed",
        TxnState::Aborted => "aborted",
    }
}

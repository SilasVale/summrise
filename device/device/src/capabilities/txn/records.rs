//! The record side of `txn.commit` and `txn.abort`: read the open record, check it is this
//! caller's to close, and end it with a receipt.

use summrise_core::txn::{Txn, TxnId, TxnState};
use summrise_core::Holder;

use crate::capabilities::terminal::PtyRegistry;
use crate::mcp::ToolError;
use crate::txns::TxnRegistry;

use super::{declined, goal_now, txn_error, AbortArgs, CommitArgs};

pub(super) fn end(
    terminal: &PtyRegistry,
    txns: &TxnRegistry,
    by: &Holder,
    tool: &str,
    arguments: CommitArgs,
    state: TxnState,
) -> Result<String, ToolError> {
    let id = TxnId::new(&arguments.txn);
    let txn = working(txns, tool, &id)?;
    refuse_task_txn(tool, &txn)?;
    let receipt = txns
        .end(
            &id,
            by,
            state,
            None,
            goal_now(terminal, &txn),
            crate::http::now_ms(),
        )
        .map_err(|error| txn_error(tool, error))?;
    Ok(receipt.to_json().to_string())
}

pub(super) fn abort(
    terminal: &PtyRegistry,
    txns: &TxnRegistry,
    by: &Holder,
    arguments: AbortArgs,
) -> Result<String, ToolError> {
    let tool = "txn.abort";
    let id = TxnId::new(&arguments.txn);
    let txn = working(txns, tool, &id)?;
    refuse_task_txn(tool, &txn)?;
    let receipt = txns
        .end(
            &id,
            by,
            TxnState::Aborted,
            arguments.reason.as_deref(),
            goal_now(terminal, &txn),
            crate::http::now_ms(),
        )
        .map_err(|error| txn_error(tool, error))?;
    Ok(receipt.to_json().to_string())
}

/// D6/D11: legacy `txn.commit`/`txn.abort` never ends a Task. The task's transaction is left
/// working, its task state and holder-current unchanged; only `task.end` (or idle expiry) ends a
/// task. The refusal is a closed tool-level error with the task id, never a txn alias.
fn refuse_task_txn(tool: &str, txn: &Txn) -> Result<(), ToolError> {
    let Some(task_id) = txn.task() else {
        return Ok(());
    };
    Err(crate::mcp::ToolError::Declined {
        kind: "task_end_required",
        message: format!(
            "{tool}: task_end_required: that transaction backs task {}; legacy txn.commit/txn.abort \
             never ends a task — call task.end {{task_id, outcome}} instead",
            task_id.as_str()
        ),
        data: Some(serde_json::json!({
            "code": "task_end_required",
            "task_id": task_id.as_str(),
        })),
    })
}

/// The record `txn.commit`/`txn.abort` names, or the typed refusal that says why there is none.
fn working(txns: &TxnRegistry, tool: &str, id: &TxnId) -> Result<Txn, ToolError> {
    let Some(txn) = txns.get(id) else {
        return Err(declined(
            tool,
            "txn_unknown",
            "no transaction with that id is open on this device; if the machine restarted, its \
             transactions were reset — begin a new transaction (create a new terminal session \
             first if you need one)",
        ));
    };
    if txn.state().is_ended() {
        // O9: the refusal names the next action, the same sentence `TxnError::Ended` carries in
        // the gate (`txn_lifecycle.rs`): `txn.begin {session, purpose}` for session work, or the
        // device-scope `txn.begin {purpose}` on the machine.
        return Err(txn_error(tool, summrise_core::txn::TxnError::Ended));
    }
    Ok(txn)
}

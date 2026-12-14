//! The panel call's closing audit: one end row per admitted call and the txn receipt beside it.
//!
//! [`panel_call_end`] settles the registry record and publishes the matching `call.end` event;
//! [`panel_txn_audit`] writes the transaction's own receipt. The shared types and the event
//! publisher stay in [`crate::http`] because other panel doors open calls too.

use super::*;

/// Reserve the resolved panel participant before audit awaits. A required operation either has a
/// real transaction or a typed refusal; only Bootstrap create may carry no transaction.

pub(crate) async fn panel_call_end(
    app: &AppState,
    mut call: PanelCall<'_>,
    error_kind: Option<&'static str>,
) {
    call.outcome = Some(error_kind.is_none());
    if error_kind.is_some() {
        if let Some(txn) = &call.txn {
            app.txns.touch(txn, now_ms());
            app.txns.record_failure(txn);
        }
    }
    #[cfg(all(test, unix))]
    panel_test_checkpoint(&call, "before_end", None).await;
    app.audit
        .end(
            call.id,
            now_ms(),
            error_kind.is_none(),
            error_kind,
            crate::mcp::Arrival::Panel,
            None,
            None,
            None,
            None,
            call.txn.as_ref().map(TxnId::as_str),
        )
        .await;
    match error_kind {
        None => publish_panel_call(
            app,
            "call.finished",
            &call.trace,
            serde_json::json!({
                "tool": call.tool,
                "door": "panel",
                "ok": true,
                "txn": call.txn.as_ref().map(TxnId::as_str),
            }),
        ),
        Some(kind) => publish_panel_call(
            app,
            "call.denied",
            &call.trace,
            serde_json::json!({
                "tool": call.tool,
                "door": "panel",
                "ok": false,
                "reason": kind,
                "txn": call.txn.as_ref().map(TxnId::as_str),
            }),
        ),
    }
    let reason = error_kind.map(|_| "the panel operation failed");
    // The registry serializes release + final ending with new admissions. No lock crosses audit
    // or publication, and only the last participant receives the unit's one actual receipt.
    if let Some(receipt) = call.release(reason) {
        #[cfg(all(test, unix))]
        panel_test_checkpoint(&call, "receipt", Some(receipt.to_json())).await;
        panel_txn_audit(app, &receipt.txn, receipt.state, &receipt.purpose).await;
    }
}

/// The durable half of a panel transaction's ending: one begin/end pair the audit can pair, with
/// the purpose on the begin row and the declared state on the end row.
async fn panel_txn_audit(app: &AppState, txn: &TxnId, state: TxnState, purpose: &str) {
    let id = app.audit.next_id();
    let (tool, outcome) = match state {
        TxnState::Committed => ("txn.commit", "committed"),
        TxnState::Aborted => ("txn.abort", "aborted"),
        TxnState::Working => return,
    };
    let args = format!("purpose={purpose}");
    app.audit
        .begin(
            id,
            now_ms(),
            tool,
            "allow",
            crate::mcp::Arrival::Panel,
            None,
            None,
            Some(&args),
            Some(txn.as_str()),
            false,
        )
        .await;
    app.audit
        .end(
            id,
            now_ms(),
            true,
            None,
            crate::mcp::Arrival::Panel,
            None,
            None,
            Some(outcome),
            None,
            Some(txn.as_str()),
        )
        .await;
}

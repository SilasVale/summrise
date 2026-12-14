//! The end of a call: its audit half, its journal row and the answer the frame carries.
//!
//! Extracted from `mcp/call.rs` (the finish cluster). `finish_invocation` stays `pub(super)`
//! because `execute_call` calls it; the helpers only it uses are private to this module.

use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{json, Value};
use summrise_core::{RowKind, TxnId};

use super::audit_summary::EndLineFacts;
use super::call::CallAudit;
use super::{
    close_browser_session_on_end, end_line_facts, row_kind_name, Arrival, CallFailure,
    DeviceServer, ToolError, TxnResolution,
};

impl DeviceServer {
    /// Write the outcome of the one capability call: its audit half, its journal row and answer.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn finish_invocation(
        &self,
        audit: &CallAudit<'_>,
        result: Result<String, ToolError>,
        session: Option<&str>,
        resolution: &TxnResolution,
        admitted: &Option<TxnId>,
        action: Option<&str>,
        purpose: Option<&str>,
        subject: Option<Value>,
    ) -> (Result<CallToolResult, CallFailure>, Option<u64>) {
        let CallAudit {
            id,
            name,
            arrival,
            peer,
            token_id,
            trace,
            ..
        } = *audit;
        match result {
            Ok(text) => {
                let (facts, ended_txn) = self
                    .finish_call(
                        id,
                        name,
                        &text,
                        session,
                        arrival,
                        peer,
                        token_id,
                        resolution.carried.as_ref(),
                    )
                    .await;
                let payload = Self::finished_payload(
                    name,
                    action,
                    arrival,
                    &facts,
                    ended_txn.as_ref(),
                    purpose,
                    &text,
                );
                let seq = self.publish_call_event("call.finished", trace, subject, payload);
                (
                    Ok(CallToolResult::success(vec![ContentBlock::text(text)])),
                    seq,
                )
            }
            Err(ToolError::Declined {
                kind,
                message,
                data,
            }) => {
                self.record_failed_call(
                    id,
                    kind,
                    arrival,
                    peer,
                    token_id,
                    resolution.carried.as_ref(),
                    admitted.as_ref(),
                )
                .await;
                let seq = self.publish_call_event(
                    "call.denied",
                    trace,
                    subject,
                    Self::denied_payload(name, action, arrival, kind, resolution.carried.as_ref()),
                );
                let failure = match data {
                    Some(data) => CallFailure::RefusedNamed(message, data),
                    None => CallFailure::Refused(message),
                };
                (Err(failure), seq)
            }
            Err(error) => {
                type FailureConstructor = fn(String) -> CallFailure;
                let (kind, message, data, failure): (
                    &'static str,
                    String,
                    Option<Value>,
                    FailureConstructor,
                ) = match error {
                    ToolError::Arguments(message) => {
                        ("arguments", message, None, CallFailure::Arguments)
                    }
                    ToolError::Refused(message) => ("refused", message, None, CallFailure::Refused),
                    ToolError::ExecutedFailure { message, data } => (
                        "executed_failure",
                        message,
                        Some(data),
                        CallFailure::Refused,
                    ),
                    ToolError::Internal(message) => {
                        ("internal", message, None, CallFailure::Internal)
                    }
                    ToolError::Declined { .. } => unreachable!("handled above"),
                };
                self.record_failed_call(
                    id,
                    kind,
                    arrival,
                    peer,
                    token_id,
                    resolution.carried.as_ref(),
                    admitted.as_ref(),
                )
                .await;
                let seq = self.publish_call_event(
                    "call.denied",
                    trace,
                    subject,
                    Self::denied_payload(name, action, arrival, kind, resolution.carried.as_ref()),
                );
                let failure = match data {
                    Some(data) => CallFailure::RefusedNamed(message, data),
                    None => failure(message),
                };
                (Err(failure), seq)
            }
        }
    }

    /// The audit end line and transaction bookkeeping one failed capability call shares.
    #[allow(clippy::too_many_arguments)]
    async fn record_failed_call(
        &self,
        id: u64,
        kind: &'static str,
        arrival: Arrival,
        peer: Option<&str>,
        token_id: Option<&str>,
        carried: Option<&TxnId>,
        admitted: Option<&TxnId>,
    ) {
        if let Some(txn) = admitted {
            self.txns.touch(txn, crate::http::now_ms());
            self.txns.record_failure(txn);
        }
        self.audit_end(
            id,
            false,
            Some(kind),
            arrival,
            peer,
            token_id,
            None,
            None,
            carried,
        )
        .await;
    }

    /// The successful call's end line and the cleanup its transaction end owns.
    ///
    /// Returns the same facts the end line was written from, so the journal half cannot disagree
    /// with the audit half.
    #[allow(clippy::too_many_arguments)]
    async fn finish_call(
        &self,
        id: u64,
        name: &str,
        text: &str,
        session: Option<&str>,
        arrival: Arrival,
        peer: Option<&str>,
        token_id: Option<&str>,
        carried: Option<&TxnId>,
    ) -> (EndLineFacts, Option<TxnId>) {
        let facts = end_line_facts(name, text);
        let ended_txn = Self::ended_txn(name, text, carried);
        self.audit_end(
            id,
            facts.ok,
            facts.error_kind,
            arrival,
            peer,
            token_id,
            facts.outcome.as_deref(),
            facts.run_id.as_deref(),
            ended_txn.as_ref(),
        )
        .await;
        // The real transaction end path: a session-bound `txn.commit`/`txn.abort` closes
        // the broker contexts that session owns right here, not on a later browser call.
        if matches!(name, "txn.commit" | "txn.abort") {
            close_browser_session_on_end(&self.browser, session).await;
        }
        (facts, ended_txn)
    }

    /// The transaction a successful call's end line names.
    ///
    /// A `txn.begin` mints its id during dispatch: its end line is the first row that can carry it.
    /// Every other call already knows its transaction.
    fn ended_txn(name: &str, text: &str, carried: Option<&TxnId>) -> Option<TxnId> {
        if name == "txn.begin" {
            serde_json::from_str::<Value>(text)
                .ok()
                .and_then(|answer| answer.get("txn").and_then(Value::as_str).map(TxnId::new))
        } else {
            carried.cloned()
        }
    }

    /// The `call.finished` journal row: the same closed-set facts the end line carries.
    fn finished_payload(
        name: &str,
        action: Option<&str>,
        arrival: Arrival,
        facts: &EndLineFacts,
        ended_txn: Option<&TxnId>,
        purpose: Option<&str>,
        text: &str,
    ) -> Value {
        let mut payload = json!({
            "tool": name,
            "door": arrival.as_str(),
            "ok": facts.ok,
            "txn": ended_txn.map(TxnId::as_str),
            "row_kind": row_kind_name(RowKind::of_row(name, action, "call.finished")),
        });
        // The same verdict the audit end line just wrote, from the same `end_line_facts`.
        // A closed-set name only: never an answer, argument, path or secret.
        if let Some(kind) = facts.error_kind {
            payload["error_kind"] = json!(kind);
        }
        // The bounded outcome and run id come from the same facts the audit end line just used, so
        // a journal-only reader cannot invent either. `summarize_outcome` and `run_id_of` are
        // `runs.exec`-gated (the transaction state words are the one exception already sourced
        // there); no answer text is copied onto this row.
        if let Some(outcome) = facts.outcome.as_deref() {
            payload["outcome"] = json!(outcome);
        }
        if let Some(run_id) = facts.run_id.as_deref() {
            payload["run_id"] = json!(run_id);
        }
        if let Some(purpose) = purpose {
            payload["purpose"] = json!(purpose);
        }
        if matches!(name, "txn.commit" | "txn.abort") {
            if let Ok(receipt) = serde_json::from_str::<Value>(text) {
                payload["receipt"] = receipt;
            }
        }
        payload
    }
}

//! The end of a call: its audit half, its journal row and the answer the frame carries.
//!
//! Extracted from `mcp/call.rs` (the finish cluster). `finish_invocation` stays `pub(super)`
//! because `execute_call` calls it; the helpers only it uses are private to this module.

use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{json, Value};
use summrise_core::{RowKind, TxnId};

use super::audit_summary::EndLineFacts;
use super::call::CallAudit;
use super::refusal::{RefusalKey, RefusalRecord};
use super::{
    close_browser_session_on_end, end_line_facts, rate_limited_data, rate_limited_message,
    row_kind_name, Arrival, AuditIdentity, CallFailure, DeviceServer, ToolError, TxnResolution,
};
use super::call::refusal_facts;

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
            started_ms,
            ..
        } = *audit;
        let now_ms = crate::http::now_ms();
        let duration_ms = now_ms.saturating_sub(started_ms).max(0) as u64;
        match result {
            Ok(text) => {
                let mut end_identity = audit.identity;
                let created_session: Option<String> = if name == "terminal.create" {
                    serde_json::from_str::<Value>(&text)
                        .ok()
                        .and_then(|answer| answer.get("id").and_then(Value::as_str).map(str::to_owned))
                } else {
                    None
                };
                if end_identity.session.is_none() {
                    end_identity.session = session.or(created_session.as_deref());
                }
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
                        &end_identity,
                        duration_ms,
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
                let mut end_identity = audit.identity;
                if end_identity.session.is_none() {
                    end_identity.session = session;
                }
                // O9 refusal storm control: the capability declined before any side effect. Count
                // the refusal; over budget the answer becomes `rate_limited` (the begin line is
                // already on disk, so the end row carries `rate_limited` and the pair stays whole).
                let (written_kind, limited) = self
                    .count_refusal_or_limit(
                        audit,
                        kind,
                        &end_identity,
                        now_ms,
                    )
                    .await;
                self.record_failed_call(
                    id,
                    written_kind,
                    arrival,
                    peer,
                    token_id,
                    resolution.carried.as_ref(),
                    admitted.as_ref(),
                    &end_identity,
                    duration_ms,
                )
                .await;
                if let Some((message, data)) = limited {
                    return (Err(CallFailure::RefusedNamed(message, data)), None);
                }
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
                let mut end_identity = audit.identity;
                if end_identity.session.is_none() {
                    end_identity.session = session;
                }
                // An executed failure ran a side effect: its end row is always audited (never
                // folded into the refusal limiter) and `internal` is not a caller refusal. Every
                // other failure is counted against the caller+tool refusal budget.
                let (written_kind, limited) = if matches!(kind, "executed_failure" | "internal") {
                    (kind, None)
                } else {
                    self.count_refusal_or_limit(audit, kind, &end_identity, now_ms)
                        .await
                };
                self.record_failed_call(
                    id,
                    written_kind,
                    arrival,
                    peer,
                    token_id,
                    resolution.carried.as_ref(),
                    admitted.as_ref(),
                    &end_identity,
                    duration_ms,
                )
                .await;
                if let Some((message, data)) = limited {
                    return (Err(CallFailure::RefusedNamed(message, data)), None);
                }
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

    /// Record a capability refusal against the caller+tool budget, or turn it into a
    /// `rate_limited` answer when the budget is already spent.
    async fn count_refusal_or_limit(
        &self,
        audit: &CallAudit<'_>,
        kind: &'static str,
        identity: &AuditIdentity<'_>,
        now_ms: i64,
    ) -> (&'static str, Option<(String, Value)>) {
        let key = RefusalKey::for_holder(audit.holder, audit.name);
        let facts = refusal_facts(identity);
        match self.refusals.record_refusal(
            &key,
            kind,
            facts.clone(),
            identity.scope.unwrap_or("local"),
            now_ms,
        ) {
            RefusalRecord::Audited { aggregates } => {
                self.audit_refusal_aggregates(audit.name, aggregates).await;
                (kind, None)
            }
            RefusalRecord::RateLimited {
                retry_after_ms,
                aggregates,
            } => {
                self.audit_refusal_aggregates(audit.name, aggregates).await;
                (
                    "rate_limited",
                    Some((
                        rate_limited_message(audit.name, retry_after_ms),
                        rate_limited_data(audit.name, retry_after_ms, &facts),
                    )),
                )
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
        identity: &AuditIdentity<'_>,
        duration_ms: u64,
    ) {
        if let Some(txn) = admitted {
            self.txns.touch(txn, crate::http::now_ms());
            self.txns.record_failure(txn);
        }
        self.audit_end_enriched(
            id,
            false,
            Some(kind),
            arrival,
            peer,
            token_id,
            None,
            None,
            carried,
            identity,
            duration_ms,
            result_word(Some(kind)),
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
        identity: &AuditIdentity<'_>,
        duration_ms: u64,
    ) -> (EndLineFacts, Option<TxnId>) {
        let facts = end_line_facts(name, text);
        let ended_txn = Self::ended_txn(name, text, carried);
        self.audit_end_enriched(
            id,
            facts.ok,
            facts.error_kind,
            arrival,
            peer,
            token_id,
            facts.outcome.as_deref(),
            facts.run_id.as_deref(),
            ended_txn.as_ref(),
            identity,
            duration_ms,
            result_word(facts.error_kind),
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

/// The closed outcome word one `end` row carries: `"ok"`, `"refused"` or `"error"`.
///
/// A refusal is a closed call-level answer (`session_not_owned`, `txn_*`, `session_required`,
/// `not_goal_writer`, `unknown_session`, `rate_limited`, ...); an error is an argument, internal
/// or executed failure. The bounded one-line `outcome` summary is unchanged for every row that
/// has one; on failures with no summary it falls back to this word.
fn result_word(error_kind: Option<&str>) -> &'static str {
    match error_kind {
        None => "ok",
        Some("arguments" | "internal" | "executed_failure" | "timeout") => "error",
        Some(_) => "refused",
    }
}

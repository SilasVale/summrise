//! The target hook: admission, local execution (no second hop), structured timeout and audit.
//!
//! Slice 2 dispatches `mcp.call` and `audit.read` to the installed hooks with the authenticated
//! mesh peer. [`DirectTarget::mcp_call`] runs the whole target side: parse the closed frame,
//! resolve the canonical view (merging a verifiable epoch proof when the caller is ahead),
//! admit, execute through the device's existing MCP server under the verified holder context,
//! write the authoritative target audit row, and return the JSON-RPC response. It never dials a
//! peer and never forwards the frame.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::admission::{admit_target, parse_epoch_proof, AdmissionContext};
use super::audit::{GroupAuditRow, RowFacts, RowRole};
use super::frame::{parse_call_params, DirectCallParams, ReplayCache};
use super::{DirectBackend, DirectError, DirectFuture, DirectHold, DirectStateView};

/// The most live page-grant nonces one target retains (bounded; fail closed at the cap).
pub const REPLAY_CACHE_CAP: usize = 4096;
/// The largest execution deadline the target will honor (O10 long class + margin).
pub const MAX_EXEC_DEADLINE_MS: u64 = 650_000;

/// What one local execution answered.
pub struct ExecOutcome {
    pub response: Value,
    /// Best-effort session id extracted from the request/response (audit only).
    pub session_id: Option<String>,
    /// Best-effort transaction id extracted from the request/response (audit only).
    pub txn_id: Option<String>,
    /// `"ok"`, `"error"` (JSON-RPC / tool error) or `"timeout"`.
    pub outcome: &'static str,
    /// A closed refusal kind when the execution timed out or was cancelled.
    pub refusal: Option<String>,
}

/// The local execution seam. Production is [`DeviceServerExecutor`] over the device's existing
/// MCP server; tests inject a deterministic recorder.
pub trait DirectExecutor: Send + Sync {
    fn execute<'a>(&'a self, call: &'a super::AdmittedCall) -> DirectFuture<'a, ExecOutcome>;
}

/// The production executor: one call into the device's existing MCP server, no network hop.
pub struct DeviceServerExecutor {
    server: Arc<crate::mcp::DeviceServer>,
}

impl DeviceServerExecutor {
    pub fn new(server: Arc<crate::mcp::DeviceServer>) -> Self {
        Self { server }
    }
}

impl DirectExecutor for DeviceServerExecutor {
    fn execute<'a>(&'a self, call: &'a super::AdmittedCall) -> DirectFuture<'a, ExecOutcome> {
        Box::pin(async move {
            // First cut (design §5): the verified holder identity is passed as the execution
            // context's token id plus exact tool scope, destructive consent and mesh arrival.
            // Holder-o9 maps `page:<caller>:<holder>` / `token:<id>:<caller>` onto first-class
            // holder kinds; the frame/grant/holder derivation does not change.
            let token_id = call.hold.execution_token_id();
            let caller = crate::mcp::Caller::Console {
                token_id: &token_id,
                scopes: &call.scope,
                allow_destructive: call.allow_destructive,
                arrival: crate::mcp::Arrival::Mesh,
                trace: Some(&call.trace),
            };
            let mut response = self.server.handle(&call.request, caller).await;
            if let Some(patterns) = &call.tool_list_filter {
                filter_tools_list(&mut response, patterns);
            }
            let outcome = response_outcome(&response);
            let (session_id, txn_id) = extract_ids(&response, call);
            ExecOutcome {
                response,
                session_id,
                txn_id,
                outcome,
                refusal: None,
            }
        })
    }
}

fn response_outcome(response: &Value) -> &'static str {
    if response.get("error").is_some() {
        return "error";
    }
    if response
        .pointer("/result/isError")
        .and_then(Value::as_bool)
        == Some(true)
    {
        return "error";
    }
    "ok"
}

fn bounded_id(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty() && text.chars().count() <= 128)
        .map(str::to_owned)
}

fn ids_from_object(object: &serde_json::Map<String, Value>) -> (Option<String>, Option<String>) {
    let session = bounded_id(object.get("session"))
        .or_else(|| bounded_id(object.get("session_id")))
        .or_else(|| bounded_id(object.get("sessionId")));
    let txn = bounded_id(object.get("txn"))
        .or_else(|| bounded_id(object.get("txn_id")))
        .or_else(|| bounded_id(object.get("txnId")));
    (session, txn)
}

fn extract_ids(response: &Value, call: &super::AdmittedCall) -> (Option<String>, Option<String>) {
    let mut session = call.session_hint.clone();
    let mut txn = call.txn_hint.clone();
    if session.is_some() && txn.is_some() {
        return (session, txn);
    }
    if let Some(object) = response
        .pointer("/result/structuredContent")
        .and_then(Value::as_object)
    {
        let (found_session, found_txn) = ids_from_object(object);
        if session.is_none() {
            session = found_session;
        }
        if txn.is_none() {
            txn = found_txn;
        }
    }
    if session.is_none() || txn.is_none() {
        if let Some(text) = response
            .pointer("/result/content/0/text")
            .and_then(Value::as_str)
            .filter(|text| text.len() <= 16 * 1024)
        {
            if let Ok(Value::Object(object)) = serde_json::from_str::<Value>(text) {
                let (found_session, found_txn) = ids_from_object(&object);
                if session.is_none() {
                    session = found_session;
                }
                if txn.is_none() {
                    txn = found_txn;
                }
            }
        }
    }
    (session, txn)
}

/// Filter a fleet-token `tools/list` answer to the token's own allowlist (same rule the old
/// aggregate applied); exact names and patterns both use the core's `permits`.
fn filter_tools_list(response: &mut Value, patterns: &[String]) {
    if let Some(tools) = response
        .pointer_mut("/result/tools")
        .and_then(Value::as_array_mut)
    {
        tools.retain(|tool| {
            tool.get("name")
                .and_then(Value::as_str)
                .map(|name| summrise_core::auth::permits(patterns, name))
                .unwrap_or(false)
        });
    }
}

fn deadline_ms_for(call: &DirectCallParams) -> u64 {
    match call.deadline_ms {
        Some(ms) => ms.clamp(1, MAX_EXEC_DEADLINE_MS),
        None => {
            let budget = crate::entry::mcp::forward::dial_wait(&call.request);
            (budget.as_millis() as u64).clamp(1, MAX_EXEC_DEADLINE_MS)
        }
    }
}

/// The installed target hook handler: one `mcp.call` frame in, one JSON-RPC body or closed
/// refusal out. `peer` is the authenticated mesh caller device id.
pub struct DirectTarget {
    backend: Arc<dyn DirectBackend>,
    executor: Arc<dyn DirectExecutor>,
    replay: ReplayCache,
}

impl DirectTarget {
    pub fn new(backend: Arc<dyn DirectBackend>, executor: Arc<dyn DirectExecutor>) -> Self {
        Self {
            backend,
            executor,
            replay: ReplayCache::new(REPLAY_CACHE_CAP),
        }
    }

    /// The bounded replay cache (tests/diagnostics).
    pub fn replay(&self) -> &ReplayCache {
        &self.replay
    }

    /// Handle one `mcp.call` frame as the target.
    pub async fn mcp_call(&self, peer: &str, params: &Value) -> Result<Value, DirectError> {
        let started = Instant::now();
        let now = self.backend.now_ms();
        let parsed = match parse_call_params(params) {
            Ok(parsed) => parsed,
            Err(error) => {
                self.record_raw_refusal(peer, params, None, None, &error, now, started)
                    .await;
                return Err(error);
            }
        };
        let Some(mut view) = self.backend.view().await else {
            return Err(DirectError::retry(
                "group_unavailable",
                "this device has no canonical group state to admit the call",
                1_000,
            ));
        };

        // Epoch proofs: a caller may carry canonical fence copies proving a newer epoch. Only the
        // node's ledger verifies/merges them; a bare higher epoch number is never accepted.
        if parsed.epoch > view.epoch {
            let Some(proof) = parsed.epoch_proof.as_deref() else {
                let error = DirectError::new(
                    "stale_epoch",
                    "the caller's group epoch is ahead of this target and carries no canonical proof",
                );
                self.record_raw_refusal(peer, params, Some(&parsed), Some(&view), &error, now, started)
                    .await;
                return Err(error);
            };
            let records = match parse_epoch_proof(proof) {
                Ok(records) => records,
                Err(error) => {
                    self.record_raw_refusal(peer, params, Some(&parsed), Some(&view), &error, now, started)
                        .await;
                    return Err(error);
                }
            };
            match self.backend.merge_epoch_proof(records).await {
                Ok(advanced) => view = advanced,
                Err(_) => {
                    let error = DirectError::new(
                        "stale_epoch",
                        "the caller's canonical epoch proof could not be verified; sync and retry",
                    );
                    self.record_raw_refusal(peer, params, Some(&parsed), Some(&view), &error, now, started)
                        .await;
                    return Err(error);
                }
            }
        }

        let admitted = match admit_target(
            peer,
            &parsed,
            &AdmissionContext {
                view: &view,
                replay: &self.replay,
                now_ms: now,
            },
        ) {
            Ok(admitted) => admitted,
            Err(error) => {
                self.record_refusal(peer, &parsed, &view, &error, now, started)
                    .await;
                return Err(error);
            }
        };

        // Execute locally under the verified holder context, bounded by the caller's deadline so
        // the target returns a structured timeout before the caller gives up.
        let budget = Duration::from_millis(deadline_ms_for(&parsed));
        let outcome = match tokio::time::timeout(budget, self.executor.execute(&admitted)).await {
            Ok(outcome) => outcome,
            Err(_) => {
                let elapsed = started.elapsed().as_millis() as u64;
                self.record_execution_row(
                    &admitted,
                    &view,
                    "timeout",
                    Some("timeout"),
                    504,
                    elapsed,
                    now,
                )
                .await;
                return Err(DirectError::new(
                    "target_timeout",
                    "the target did not finish the call before its deadline",
                ));
            }
        };
        let elapsed = started.elapsed().as_millis() as u64;
        if outcome.outcome == "timeout" {
            let refusal = outcome.refusal.as_deref().unwrap_or("timeout");
            self.record_execution_row(
                &admitted,
                &view,
                "timeout",
                Some(refusal),
                504,
                elapsed,
                now,
            )
            .await;
            return Err(DirectError::new(
                "target_timeout",
                "the target did not finish the call before its deadline",
            ));
        }
        let duration_ms = if elapsed == 0 { 1 } else { elapsed };
        let status = 200;
        self.record_execution_row_with_ids(
            &admitted,
            &view,
            outcome.outcome,
            outcome.refusal.as_deref(),
            status,
            outcome.session_id.as_deref(),
            outcome.txn_id.as_deref(),
            duration_ms,
            now,
        )
        .await;
        Ok(outcome.response)
    }

    /// Handle one member-authorized `audit.read` request: only this device's group-scope rows,
    /// never local-only rows, bounded to 200.
    pub async fn audit_read(&self, peer: &str, params: &Value) -> Result<Value, DirectError> {
        let object = params
            .as_object()
            .ok_or_else(|| DirectError::new("invalid_request", "audit.read params must be one object"))?;
        for key in object.keys() {
            if !matches!(key.as_str(), "group_id" | "limit") {
                return Err(DirectError::new(
                    "invalid_request",
                    "audit.read accepts only group_id and limit",
                ));
            }
        }
        let limit = match object.get("limit") {
            None => 50usize,
            Some(value) => value
                .as_u64()
                .map(|value| value.clamp(1, 200) as usize)
                .ok_or_else(|| {
                    DirectError::new("invalid_request", "audit.read limit must be a number")
                })?,
        };
        let Some(view) = self.backend.view().await else {
            return Err(DirectError::retry(
                "group_unavailable",
                "this device has no canonical group state",
                1_000,
            ));
        };
        if !view.is_member(peer) {
            return Err(DirectError::new(
                "not_a_member",
                "only a current member can read group Activity rows",
            ));
        }
        if let Some(group_id) = object.get("group_id").and_then(Value::as_str) {
            if group_id != view.group_id {
                return Err(DirectError::new(
                    "not_a_member",
                    "that group is not this device's group",
                ));
            }
        }
        let rows = self.backend.audit().read_newest(limit).await;
        let rows = serde_json::to_value(&rows).unwrap_or_else(|_| json!([]));
        Ok(json!({
            "rows": rows,
            "observed_ms": self.backend.now_ms(),
        }))
    }

    #[allow(clippy::too_many_arguments)]
    async fn record_execution_row(
        &self,
        admitted: &super::AdmittedCall,
        view: &DirectStateView,
        outcome: &str,
        refusal: Option<&str>,
        status: u16,
        elapsed: u64,
        now: u64,
    ) {
        self.record_execution_row_with_ids(
            admitted,
            view,
            outcome,
            refusal,
            status,
            admitted.session_hint.as_deref(),
            admitted.txn_hint.as_deref(),
            elapsed.max(1),
            now,
        )
        .await;
    }

    #[allow(clippy::too_many_arguments)]
    async fn record_execution_row_with_ids(
        &self,
        admitted: &super::AdmittedCall,
        view: &DirectStateView,
        outcome: &str,
        refusal: Option<&str>,
        status: u16,
        session_id: Option<&str>,
        txn_id: Option<&str>,
        duration_ms: u64,
        now: u64,
    ) {
        let hold = &admitted.hold;
        let row = GroupAuditRow::new(RowFacts {
            role: RowRole::Target,
            ts_ms: now,
            trace: &admitted.trace,
            group_id: &view.group_id,
            caller_device_id: &admitted.caller_device_id,
            target_device_id: &view.this_device_id,
            door: admitted.door.as_str(),
            credential_kind: admitted.credential_kind,
            credential_id: &admitted.credential_id,
            token_id: admitted.token_id.as_deref().unwrap_or(""),
            holder_id: &hold.holder_id(),
            method: &admitted.method,
            tool: admitted.tool.as_deref(),
            session_id,
            txn_id,
            epoch: view.epoch,
            duration_ms,
            status,
            outcome,
            refusal,
            reached: true,
        });
        self.backend.audit().append(&row).await;
    }

    async fn record_refusal(
        &self,
        peer: &str,
        parsed: &DirectCallParams,
        view: &DirectStateView,
        error: &DirectError,
        now: u64,
        started: Instant,
    ) {
        let _ = peer;
        let hold = match (&parsed.door, &parsed.credential) {
            (_, super::frame::DirectCredential::PageGrant { grant }) => {
                DirectHold::page(peer, grant.page_holder.clone())
            }
            (_, super::frame::DirectCredential::FleetToken { .. }) => {
                // Never write a presented bearer; the token id is unknown when it did not match.
                DirectHold::token("unmatched", peer.to_owned())
            }
        };
        let tool = parsed
            .request
            .pointer("/params/name")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let method = parsed
            .request
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let credential_kind = match parsed.door {
            super::frame::Door::Page => "page_grant",
            super::frame::Door::Fleet => "fleet_token",
        };
        let credential_id = match parsed.door {
            super::frame::Door::Page => hold.holder_id(),
            super::frame::Door::Fleet => String::new(),
        };
        let row = GroupAuditRow::new(RowFacts {
            role: RowRole::Target,
            ts_ms: now,
            trace: &parsed.trace,
            group_id: &view.group_id,
            caller_device_id: peer,
            target_device_id: &view.this_device_id,
            door: parsed.door.as_str(),
            credential_kind,
            credential_id: &credential_id,
            // The matched token id is only known after verification; a refusal before that
            // carries no id (never the bearer).
            token_id: "",
            holder_id: &hold.holder_id(),
            method: &method,
            tool: tool.as_deref(),
            session_id: None,
            txn_id: None,
            epoch: view.epoch,
            duration_ms: started.elapsed().as_millis() as u64,
            status: error.http_status(),
            outcome: "refused",
            refusal: Some(&error.code),
            reached: true,
        });
        self.backend.audit().append(&row).await;
    }

    /// A refusal before `parse_call_params` produced a typed frame: extract only what is safe
    /// (valid trace/ids/closed kind), never the raw credential or body.
    async fn record_raw_refusal(
        &self,
        peer: &str,
        raw: &Value,
        parsed: Option<&DirectCallParams>,
        view: Option<&DirectStateView>,
        error: &DirectError,
        now: u64,
        started: Instant,
    ) {
        let trace = raw
            .get("trace")
            .and_then(Value::as_str)
            .filter(|trace| super::admission::valid_trace(trace))
            .unwrap_or("");
        if trace.is_empty() {
            // A malformed frame without a valid trace is not written to the bounded audit store
            // (it cannot be joined and must not be a write-amplification vector). The refusal and
            // the closed error still answer; O9 owns per-caller refusal rate limiting.
            return;
        }
        let Some(view) = view else { return };
        let Some(parsed) = parsed else {
            // Malformed frame with a valid trace: minimal closed row, no raw fields echoed.
            let row = GroupAuditRow::new(RowFacts {
                role: RowRole::Target,
                ts_ms: now,
                trace,
                group_id: &view.group_id,
                caller_device_id: peer,
                target_device_id: &view.this_device_id,
                door: raw.get("door").and_then(Value::as_str).unwrap_or(""),
                credential_kind: "",
                credential_id: "",
                token_id: "",
                holder_id: "",
                method: "",
                tool: None,
                session_id: None,
                txn_id: None,
                epoch: view.epoch,
                duration_ms: started.elapsed().as_millis() as u64,
                status: error.http_status(),
                outcome: "refused",
                refusal: Some(&error.code),
                reached: true,
            });
            self.backend.audit().append(&row).await;
            return;
        };
        self.record_refusal(peer, parsed, view, error, now, started)
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_list_filter_keeps_only_covered_tools_and_patterns() {
        let mut response = json!({
            "jsonrpc": "2.0", "id": 1,
            "result": {"tools": [
                {"name": "files.list"}, {"name": "files.read"}, {"name": "terminal.create"}
            ]}
        });
        filter_tools_list(&mut response, &["files.*".to_owned()]);
        let names: Vec<&str> = response["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect();
        assert_eq!(names, vec!["files.list", "files.read"]);
    }

    #[test]
    fn response_outcome_names_errors_and_ok() {
        assert_eq!(response_outcome(&json!({"result": {"content": []}})), "ok");
        assert_eq!(
            response_outcome(&json!({"result": {"isError": true}})),
            "error"
        );
        assert_eq!(
            response_outcome(&json!({"error": {"code": -32601}})),
            "error"
        );
    }
}

//! Break-glass stop: pause all AI work, cancel pending approvals and every in-flight call.
//!
//! Split from `mcp/operator.rs` to keep that module within the monolith ratchet cap. The local
//! page route is `POST /api/local/operator/stop` (`http/operator.rs`); resume stays
//! `POST /api/local/operator/pause {scope:"all", paused:false}`.

use serde_json::{json, Value};

use super::operator::audit_unavailable_error;
use super::DeviceServer;
use crate::operator::events::EmittedRow;
use crate::operator::OperatorError;
use crate::remote::CancelReason;

impl DeviceServer {
    /// `POST /api/local/operator/stop`: the break-glass stop. Pauses all AI work, cancels every
    /// pending approval and every in-flight call, and reports what it ended. Audited with the
    /// existing `operator.paused` row (`reason:"operator_stop"`); resume stays
    /// `POST /api/local/operator/pause {scope:"all", paused:false}`. Idempotent: a second stop
    /// while already paused still cancels anything in flight and answers `changed:false`.
    pub(crate) async fn operator_stop(&self) -> Result<Value, OperatorError> {
        let now_ms = crate::http::now_ms();
        // 1. Pause all AI work first: new calls refuse `operator_paused`; page calls stay exempt.
        let (changed, now_paused, revision) = self.operator.control.set_operator_paused(true);
        let payload = json!({
            "scope": "all",
            "paused": now_paused,
            "operator_paused": now_paused,
            "revision": revision,
            "reason": "operator_stop",
            "at_ms": now_ms,
        });
        let row = EmittedRow::new(
            "operator.paused",
            "local",
            self.operator.device_id(),
            payload,
        );
        if !self.emit_operator(row, now_ms).await {
            if changed {
                let _ = self.operator.control.set_operator_paused(false);
            }
            return Err(audit_unavailable_error());
        }
        // 2. Snapshot what is live now, before cancelling anything: a call woken from an approval
        //    wait can unwind before this handler returns, so the counts describe what this stop
        //    ended rather than what happened to remain registered at the end.
        let in_flight: Vec<String> = self
            .operator
            .calls
            .list()
            .into_iter()
            .map(|call| call.trace)
            .collect();
        let pending_before: Vec<String> = self.operator.approvals.list(None)["pending"]
            .as_array()
            .map(|pending| {
                pending
                    .iter()
                    .filter_map(|entry| entry["approval_id"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        // 3. Cancel every in-flight call: its capability observes the control (runs.exec stops
        //    and ends `cancelled`) and a parked approval waiter wakes and refuses.
        let mut calls_cancelled = 0usize;
        for trace in &in_flight {
            if self
                .operator
                .calls
                .cancel_trace(trace, CancelReason::CallerCancelled)
                .is_some()
            {
                calls_cancelled += 1;
            }
        }
        // 4. Cancel every pending approval. A waiter woken in step 3 may already have cancelled
        //    and audited its own as `operator_cancelled`; `cancel_all` takes the rest as
        //    `operator_paused` (the same reason `operator_pause` uses).
        let changes = self
            .operator
            .approvals
            .cancel_all("operator_paused", now_ms);
        let _ = self.emit_approval_changes(&changes, now_ms).await;
        // 5. Count every approval that was pending at stop entry and is now cancelled — whether
        //    this handler or the woken waiter recorded the transition — plus any approval created
        //    in the race window that this handler cancelled.
        let after = self.operator.approvals.list(None);
        let pending_after: Vec<&str> = after["pending"]
            .as_array()
            .map(|pending| {
                pending
                    .iter()
                    .filter_map(|entry| entry["approval_id"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        let cancelled_recent: Vec<&str> = after["recent"]
            .as_array()
            .map(|recent| {
                recent
                    .iter()
                    .filter(|entry| entry["state"] == "cancelled")
                    .filter_map(|entry| entry["approval_id"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        let approvals_cancelled = pending_before
            .iter()
            .filter(|id| {
                !pending_after.contains(&id.as_str()) && cancelled_recent.contains(&id.as_str())
            })
            .count()
            + changes
                .iter()
                .filter(|change| !pending_before.contains(&change.facts.approval_id))
                .count();
        Ok(json!({
            "v": 1,
            "ok": true,
            "scope": "all",
            "paused": now_paused,
            "changed": changed,
            "operator_paused": now_paused,
            "revision": revision,
            "approvals_cancelled": approvals_cancelled,
            "calls_cancelled": calls_cancelled,
            "at_ms": now_ms,
        }))
    }
}

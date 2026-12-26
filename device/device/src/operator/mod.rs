//! Operator control state: approval policy and pending approvals, pause/resume, in-flight call
//! cancellation, handover records and local-page presence.
//!
//! Everything here is boot-scoped process memory except the device-local approval policy file
//! (`<data>/approval-policy.json`); the durable evidence is the audit log and the event journal.
//! Only the local page's loopback + same-origin routes drive this state (see `http/operator.rs`);
//! no MCP tool or group/mesh op reaches it.

#![allow(dead_code)] // a few accessors serve tests or the operator snapshot only

pub(crate) mod access;
pub(crate) mod approval;
pub(crate) mod control;
pub(crate) mod events;
pub(crate) mod inflight;
pub(crate) mod policy;
pub(crate) mod presence;

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use rand_core::{OsRng, RngCore};

use crate::mcp::Audit;
use crate::operator::access::AccessState;
use crate::operator::approval::ApprovalRegistry;
use crate::operator::control::OperatorControl;
use crate::operator::inflight::OperatorCalls;
use crate::operator::policy::PolicyStore;
use crate::operator::presence::PagePresence;

/// The one operator state this process owns. Boot-scoped: live approvals, pause flags, in-flight
/// calls and handover records do not survive a device restart (the audit log does).
pub(crate) struct OperatorState {
    pub(crate) control: OperatorControl,
    pub(crate) approvals: ApprovalRegistry,
    pub(crate) calls: Arc<OperatorCalls>,
    pub(crate) policy: PolicyStore,
    /// AI tool profiles (device-local file) and boot-scoped Access observations.
    pub(crate) access: AccessState,
    pub(crate) presence: PagePresence,
    /// Per-task handover serialization (takeover/handback/end); a concurrent operator operation
    /// on the same task is refused `handover_busy`.
    handover_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

/// One operator endpoint refusal: closed code, HTTP status and bounded extra fields.
#[derive(Clone, Debug)]
pub(crate) struct OperatorError {
    pub(crate) status: u16,
    pub(crate) code: &'static str,
    pub(crate) message: String,
    /// Extra closed fields merged into both the error object and the body.
    pub(crate) extra: Value,
}

impl OperatorError {
    pub(crate) fn new(status: u16, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            extra: Value::Null,
        }
    }

    pub(crate) fn with_extra(mut self, extra: Value) -> Self {
        self.extra = extra;
        self
    }

    /// The `{"error":{"code","message",...},"message":..., ...}` error body the operator
    /// endpoints answer.
    pub(crate) fn body(&self) -> Value {
        let mut error = json!({ "code": self.code, "message": self.message });
        let mut body = json!({ "error": error.clone(), "message": self.message });
        if let Some(extra) = self.extra.as_object() {
            for (key, value) in extra {
                error[key] = value.clone();
                body[key] = value.clone();
            }
            body["error"] = error;
        }
        body
    }
}

/// Cryptographically random lowercase hex (`bytes` bytes → `2*bytes` characters).
pub(crate) fn random_hex(bytes: usize) -> String {
    let mut random = vec![0u8; bytes];
    OsRng.fill_bytes(&mut random);
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes * 2);
    for byte in random {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

/// A held per-task handover lock (released on drop).
pub(crate) struct TaskLockGuard {
    _guard: tokio::sync::OwnedMutexGuard<()>,
}

impl OperatorState {
    /// Try to take the per-task handover lock; `None` when another operator operation on the
    /// same task is in progress (`409 handover_busy`).
    pub(crate) fn try_task_lock(&self, task_id: &str) -> Option<TaskLockGuard> {
        let mut locks = self
            .handover_locks
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let entry = Arc::clone(
            locks
                .entry(task_id.to_owned())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
        );
        drop(locks);
        entry
            .try_lock_owned()
            .ok()
            .map(|guard| TaskLockGuard { _guard: guard })
    }
}

impl OperatorState {
    /// Load the device-local approval policy (missing → auto defaults; corrupt → conservative
    /// asking fallback, never less asking) and open the
    /// in-memory operator state for one boot.
    pub(crate) fn load(data: &Path) -> Arc<Self> {
        let device_id = crate::identity::peer_id(data)
            .ok()
            .flatten()
            .unwrap_or_default();
        Arc::new(OperatorState {
            control: OperatorControl::new(),
            approvals: ApprovalRegistry::new(device_id.clone()),
            calls: Arc::new(OperatorCalls::new()),
            policy: PolicyStore::load(data),
            access: AccessState::load(data),
            presence: PagePresence::new(),
            handover_locks: Mutex::new(HashMap::new()),
        })
    }

    /// Register one active local `/events` SSE viewer. The guard's drop decrements the count; when
    /// the last page connection closes, pending approvals are cancelled (`page_closed`) and their
    /// transitions are audited and published.
    pub(crate) fn enter_page_viewer(
        self: &Arc<Self>,
        audit: Arc<Audit>,
        bus: Option<Arc<summrise_bus::Bus>>,
    ) -> presence::PageViewerGuard {
        self.enter_page_viewer_with(audit, bus, true)
    }

    /// Register one active local `/events` SSE viewer with its approval capability (`false` for
    /// the 2.2.14+ read-only workbench, which has no approval card; `true` for a legacy
    /// approval-capable page or API/test caller). The guard's drop decrements the matching count;
    /// when the last approval-capable connection closes, pending approvals are cancelled
    /// (`page_closed`) and their transitions are audited and published.
    pub(crate) fn enter_page_viewer_with(
        self: &Arc<Self>,
        audit: Arc<Audit>,
        bus: Option<Arc<summrise_bus::Bus>>,
        approval_capable: bool,
    ) -> presence::PageViewerGuard {
        presence::PageViewerGuard::new(Arc::clone(self), audit, bus, approval_capable)
    }

    pub(crate) fn device_id(&self) -> &str {
        self.approvals.device_id()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operator_state_loads_defaults_on_an_empty_data_dir() {
        let dir = crate::test_support::TempDir::new("operator-state-load");
        let state = OperatorState::load(&dir);
        assert_eq!(state.device_id(), "");
        assert!(!state.control.is_operator_paused());
        assert_eq!(state.approvals.pending_count(), 0);
        assert_eq!(state.policy.view()["revision"], 1);
        assert_eq!(
            state.policy.effective("install"),
            policy::PolicyScope::default()
        );
        assert_eq!(state.presence.count(), 0);
    }

    #[test]
    fn operator_error_bodies_are_closed_and_merge_extra_fields() {
        let plain = OperatorError::new(404, "task_unknown", "no such task");
        let body = plain.body();
        assert_eq!(body["error"]["code"], "task_unknown");
        assert_eq!(body["message"], "no such task");
        let extra = OperatorError::new(409, "calls_in_flight", "two calls remain")
            .with_extra(json!({ "calls": [{ "trace": "call-1", "tool": "runs.exec" }] }));
        let body = extra.body();
        assert_eq!(body["error"]["code"], "calls_in_flight");
        assert_eq!(body["calls"][0]["trace"], "call-1");
        assert_eq!(body["error"]["calls"][0]["tool"], "runs.exec");
    }

    #[tokio::test]
    async fn the_task_lock_refuses_a_second_operator_operation_on_the_same_task() {
        let dir = crate::test_support::TempDir::new("operator-lock");
        let state = OperatorState::load(&dir);
        let guard = state.try_task_lock("task-a").expect("first lock");
        assert!(state.try_task_lock("task-a").is_none(), "same task is busy");
        assert!(
            state.try_task_lock("task-b").is_some(),
            "another task is independent"
        );
        drop(guard);
        assert!(state.try_task_lock("task-a").is_some(), "released on drop");
    }
}

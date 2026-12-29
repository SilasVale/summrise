//! Local operator control on the MCP call path: pause/resume gates, the approval gate, in-flight
//! cancellation and atomic takeover / handback / end.
//!
//! Everything here is reached only from the local page's loopback + same-origin routes
//! (`http/operator.rs`) or from the call gate. No MCP tool, group route or mesh op invokes these
//! methods for the AI: the AI cannot pause, resume, approve, take over, hand back or end.

use std::time::Duration;

use serde_json::{json, Map, Value};
use summrise_core::{Holder, HolderKind, TaskId, TaskOrigin, TaskState};

use super::call::{CallAudit, GateAnswer};
use super::task_lifecycle::is_operator;
use super::{CallFailure, Caller, DeviceServer, TxnResolution};
use crate::capabilities::terminal::SessionId;
use crate::operator::approval::{
    self, ApprovalSpec, ApprovalState, ApprovalSubject, REASON_HANDED_OVER,
    REASON_OPERATOR_CANCELLED, REASON_TASK_ENDED,
};
use crate::operator::events::{self, EmittedRow};
use crate::operator::inflight::InFlightSummary;
use crate::operator::policy::{self, PolicyAction};
use crate::operator::{random_hex, OperatorError};
use crate::remote::{CallControl, CancelReason};
use crate::txns::{Task, TaskError, TaskSession};

/// How long takeover/end waits for cancelled in-flight calls to end before refusing with
/// `calls_in_flight` (inside the page's action timeout).
pub(crate) const TAKEOVER_DRAIN_MS: u64 = 5_000;

/// The credential key a policy is read for: derived from the verified caller/credential only,
/// never from `clientInfo`. Operator doors (`panel`, `page`, legacy console operator) have none.
pub(crate) fn client_key(caller: Caller<'_>, holder: &Holder) -> Option<String> {
    match caller {
        Caller::Owner => Some("install".to_owned()),
        Caller::Panel => None,
        Caller::Granted { .. } => Some("grant".to_owned()),
        Caller::Console { token_id, .. } => {
            if matches!(
                holder.kind,
                HolderKind::Page | HolderKind::Panel | HolderKind::Console
            ) {
                return None;
            }
            match holder.kind {
                HolderKind::Token => {
                    let record = holder
                        .token_record_id()
                        .map(str::to_owned)
                        .unwrap_or_else(|| token_id.to_owned());
                    Some(format!("token:{record}"))
                }
                _ => None,
            }
        }
        Caller::Principal { principal, .. } => Some(format!("principal:{}", principal.principal)),
        Caller::Direct {
            holder,
            credential_kind,
            credential_id,
            ..
        } => {
            if holder.kind == HolderKind::Page || credential_kind == "page_grant" {
                None
            } else {
                Some(format!("token:{credential_id}"))
            }
        }
    }
}

/// The closed holder facts an operator row / handover record carries (never a secret).
fn holder_facts(holder: &Holder) -> Value {
    let (credential_kind, credential_id) = match holder.kind {
        HolderKind::Page => ("page_grant", holder.identity()),
        HolderKind::Token if holder.caller_device_id().is_some() => (
            "fleet_token",
            holder
                .token_record_id()
                .map(str::to_owned)
                .unwrap_or_else(|| holder.identity()),
        ),
        HolderKind::Token => (
            "token",
            holder.token_id.clone().unwrap_or_else(|| holder.identity()),
        ),
        HolderKind::Install => ("install_token", "install".to_owned()),
        HolderKind::Panel => ("local_page", "panel".to_owned()),
        HolderKind::Console => (
            "console_operator",
            holder
                .token_id
                .clone()
                .unwrap_or_else(|| "operator".to_owned()),
        ),
        HolderKind::Grant => ("console_grant", holder.identity()),
        HolderKind::Mesh => ("mesh_grant", holder.identity()),
    };
    json!({
        "holder_kind": holder.kind.as_str(),
        "holder_id": holder.identity(),
        "credential_kind": credential_kind,
        "credential_id": credential_id,
    })
}

fn operator_refusal_data(
    code: &'static str,
    detail: &str,
    audit: &CallAudit<'_>,
    cause: &str,
    extra: Value,
) -> Value {
    let mut data = json!({
        "code": code,
        "message": format!("{code}: {detail}"),
        "tool": audit.name,
        "call": audit.trace,
        "cause": cause,
        "retryable": false,
    });
    if let Some(task_id) = &audit.task_id {
        data["task_id"] = json!(task_id.as_str());
    }
    if let Some(session) = audit.identity.session {
        data["session_id"] = json!(session);
    }
    if let Some(extra) = extra.as_object() {
        for (key, value) in extra {
            data[key] = value.clone();
        }
    }
    data
}

fn task_error_status(error: &TaskError) -> (u16, &'static str, Value) {
    match error {
        TaskError::Unknown => (404, "task_unknown", json!({})),
        TaskError::Ended { state } => (409, "task_ended", json!({ "state": state.as_str() })),
        TaskError::HandedOver => (409, "task_handed_over", json!({ "state": "handed_over" })),
        TaskError::NotOwned => (403, "task_not_owned", json!({})),
        other => (409, other.code(), other.data()),
    }
}

/// Normalize one `sessions` selector (`terminal:<id>`, `browser:<target>`, `run:<id>`, or the
/// bare task-session id) to the task's session key.
fn normalize_session_selector(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 256 {
        return None;
    }
    if let Some(id) = raw.strip_prefix("terminal:") {
        return (!id.is_empty()).then(|| id.to_owned());
    }
    Some(raw.to_owned())
}

/// Resolve the takeover/handback/end session selection against one task's session map.
fn select_sessions(
    task: &Task,
    requested: Option<&[String]>,
    task_id: &str,
) -> Result<Vec<TaskSession>, OperatorError> {
    let transferable = |session: &TaskSession| {
        matches!(session.kind, "terminal" | "browser" | "run") && session.state == "open"
    };
    let selected = match requested {
        Some(requested) => {
            let mut selected: Vec<TaskSession> = Vec::new();
            for raw in requested {
                let Some(key) = normalize_session_selector(raw) else {
                    return Err(OperatorError::new(
                        409,
                        "no_handover_sessions",
                        "the requested session selector is not valid",
                    )
                    .with_extra(json!({ "task_id": task_id, "sessions": [raw] })));
                };
                let Some(session) = task.sessions.get(&key) else {
                    return Err(OperatorError::new(
                        409,
                        "no_handover_sessions",
                        format!("`{raw}` is not a session of this task"),
                    )
                    .with_extra(json!({ "task_id": task_id, "sessions": [raw] })));
                };
                if !transferable(session) {
                    return Err(OperatorError::new(
                        409,
                        "no_handover_sessions",
                        format!("`{raw}` is not an open handover-able session"),
                    )
                    .with_extra(json!({ "task_id": task_id, "sessions": [raw] })));
                }
                if !selected.iter().any(|existing| existing.id == session.id) {
                    selected.push(session.clone());
                }
            }
            selected
        }
        None => task
            .sessions
            .values()
            .filter(|session| transferable(session))
            .cloned()
            .collect(),
    };
    if selected.is_empty() {
        return Err(OperatorError::new(
            409,
            "no_handover_sessions",
            "this task has no open sessions to hand over",
        )
        .with_extra(json!({ "task_id": task_id })));
    }
    Ok(selected)
}

fn sanitize_reason(reason: Option<&str>) -> Option<String> {
    let reason = reason?;
    let text: String = reason
        .chars()
        .filter(|character| !character.is_control())
        .take(80)
        .collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

impl DeviceServer {
    /// The boot-scoped operator state (shared with the page routes).
    pub(crate) fn operator(&self) -> &std::sync::Arc<crate::operator::OperatorState> {
        &self.operator
    }

    /// Write the audit/journal rows for approval transitions (expiry, cancellation, decision).
    pub(super) async fn emit_approval_changes(
        &self,
        changes: &[approval::ApprovalChange],
        now_ms: i64,
    ) -> bool {
        let mut ok = true;
        for change in changes {
            let row = change.decided_row();
            ok &= events::emit(self.audit.as_ref(), self.bus.as_deref(), row, now_ms).await;
        }
        ok
    }

    /// Write one operator audit row + journal event; answers whether the audit row is on disk.
    pub(super) async fn emit_operator(&self, row: EmittedRow, now_ms: i64) -> bool {
        events::emit(self.audit.as_ref(), self.bus.as_deref(), row, now_ms).await
    }

    /// Build one refusal pair (audit ask/deny + `call.denied` event) for a call refused by the
    /// pause or approval gate. `decision` is `"deny"` for pause, `"ask"` for approval outcomes.
    pub(super) async fn refuse_gate(
        &self,
        audit: &CallAudit<'_>,
        resolution: &TxnResolution,
        subject: Option<Value>,
        decision: &str,
        code: &'static str,
        detail: &str,
        cause: &str,
        extra: Value,
    ) -> Box<GateAnswer> {
        let message = format!("{}: {code}: {detail}", audit.name);
        let data = operator_refusal_data(code, detail, audit, cause, extra);
        let denial = self
            .deny(
                audit,
                decision,
                code,
                resolution.counted.as_ref(),
                resolution.carried.as_ref(),
                subject,
            )
            .await;
        denial.into_answer(CallFailure::RefusedNamed(message, data))
    }

    /// The pause gate, before authorization: global `operator_paused` and (for `task.*` calls)
    /// the named task's state/pause. Task-bound calls' own state/pause/handed-over refusals are
    /// decided in scope resolution before this; page calls (`is_operator`) are exempt.
    pub(super) async fn pause_gate(
        &self,
        audit: &CallAudit<'_>,
        resolution: &TxnResolution,
        subject: Option<Value>,
    ) -> Result<Option<Value>, Box<GateAnswer>> {
        if is_operator(audit.holder) {
            return Ok(subject);
        }
        // Reconnect: the same holder resuming its detached task through a task-bound call or
        // `task.status` clears `ai_detached` and announces `task.attached` (a task-bound work call
        // normally clears it in scope resolution; this covers `task.*` reads and refused calls).
        // A call already cancelled (its session closed or the caller cancelled) is unwinding, not
        // reconnecting: it must leave the disconnect hook's `ai_detached` in place.
        if let Some(task_id) = audit.task_id.as_ref() {
            let now_ms = crate::http::now_ms();
            if let Some(task) = self.txns.task(task_id) {
                if task.ai_detached
                    && task.effective_holder() == audit.holder
                    && audit.control.reason().is_none()
                {
                    if let Some(updated) = self.txns.mark_task_attached(task_id, now_ms) {
                        let _ = super::publish_task_event(
                            self.bus.as_deref(),
                            "task.attached",
                            subject.as_ref(),
                            Some(audit.trace),
                            updated.event_facts(Some(audit.trace)),
                        );
                    }
                }
            }
        }
        let name = audit.name;
        // `task.list`/`task.status` are reads: they stay available while paused so a client (and
        // the page) can observe state and resume.
        if name.starts_with("task.") && !matches!(name, "task.begin" | "task.update" | "task.end") {
            return Ok(subject);
        }
        if name.starts_with("task.") {
            if let Some(task) = audit.task_id.as_ref().and_then(|id| self.txns.task(id)) {
                if task.state.is_ended() {
                    return Err(self
                        .refuse_gate(
                            audit,
                            resolution,
                            subject,
                            "deny",
                            "task_ended",
                            &format!("the task is {}; begin a new task with `task.begin`", task.state.as_str()),
                            "task_ended",
                            json!({ "task_id": task.id.as_str(), "state": task.state.as_str(), "retryable": false }),
                        )
                        .await);
                }
                if task.state == TaskState::HandedOver {
                    return Err(self
                        .refuse_gate(
                            audit,
                            resolution,
                            subject,
                            "deny",
                            "task_handed_over",
                            "the operator took this task over; the AI cannot change or end it",
                            "handed_over",
                            json!({ "task_id": task.id.as_str(), "state": "handed_over", "retryable": false }),
                        )
                        .await);
                }
                if task.paused {
                    return Err(self
                        .refuse_gate(
                            audit,
                            resolution,
                            subject,
                            "deny",
                            "task_paused",
                            "the operator paused this task; it accepts calls again after the operator resumes it",
                            "task_paused",
                            json!({
                                "task_id": task.id.as_str(),
                                "state": "running",
                                "scope": "task",
                                "retryable": true,
                                "retry_after_ms": 1000,
                            }),
                        )
                        .await);
                }
            }
        }
        // Race guard (takeover/end): a work call can resolve its task scope before the operator
        // pauses or takes over the task and register only after `cancel_task`/`drain_task` ran.
        // Re-read the live task here — after registration, before authorization/approval/dispatch
        // — so such a call is refused instead of running under a paused or handed-over task.
        if !name.starts_with("task.") {
            if let Some(task) = audit
                .task_id
                .as_ref()
                .or_else(|| resolution.task.as_ref().map(|task| &task.id))
                .and_then(|id| self.txns.task(id))
            {
                if task.state.is_ended() {
                    return Err(self
                        .refuse_gate(
                            audit,
                            resolution,
                            subject,
                            "deny",
                            "task_ended",
                            &format!(
                                "the task is {}; begin a new task with `task.begin`",
                                task.state.as_str()
                            ),
                            "task_ended",
                            json!({ "task_id": task.id.as_str(), "state": task.state.as_str(), "retryable": false }),
                        )
                        .await);
                }
                if task.state == TaskState::HandedOver {
                    return Err(self
                        .refuse_gate(
                            audit,
                            resolution,
                            subject,
                            "deny",
                            "task_handed_over",
                            "the operator took this task over; the AI cannot act on it",
                            "handed_over",
                            json!({ "task_id": task.id.as_str(), "state": "handed_over", "retryable": false }),
                        )
                        .await);
                }
                if task.paused {
                    return Err(self
                        .refuse_gate(
                            audit,
                            resolution,
                            subject,
                            "deny",
                            "task_paused",
                            "the operator paused this task; it accepts calls again after the operator resumes it",
                            "task_paused",
                            json!({
                                "task_id": task.id.as_str(),
                                "state": "running",
                                "scope": "task",
                                "retryable": true,
                                "retry_after_ms": 1000,
                            }),
                        )
                        .await);
                }
            }
        }
        if self.operator.control.is_operator_paused() {
            return Err(self
                .refuse_gate(
                    audit,
                    resolution,
                    subject,
                    "deny",
                    "operator_paused",
                    "the operator paused all AI work on this device; it resumes only when the operator resumes it",
                    "operator_paused",
                    json!({
                        "scope": "all",
                        "retryable": true,
                        "retry_after_ms": 1000,
                    }),
                )
                .await);
        }
        Ok(subject)
    }

    /// Whether the approval policy (and the authorization's `Ask`) means this call must wait for
    /// one local-page decision. Pure read: writes nothing and publishes nothing, so a caller can
    /// decide event ordering (publish `call.started` before `approval.requested`) and only create
    /// an auto task once the call is allowed. Page/operator calls never ask.
    pub(super) fn approval_needed(
        &self,
        audit: &CallAudit<'_>,
        caller: Caller<'_>,
        authorize_ask: bool,
    ) -> bool {
        if is_operator(audit.holder) {
            return false;
        }
        let key = client_key(caller, audit.holder);
        let scope = self.operator.policy.effective(key.as_deref().unwrap_or(""));
        if let (Some(key), Some(client)) = (key.as_deref(), audit.client) {
            let label = match &client.version {
                Some(version) => format!("{} {}", client.name, version),
                None => client.name.clone(),
            };
            self.operator.policy.note_label(key, &label);
        }
        policy::policy_action(audit.name, &scope, authorize_ask) == PolicyAction::Ask
    }

    /// The approval/policy gate. A call whose authorization did not deny it either passes
    /// (`Allow`) or waits for one page decision (`Ask`). `Deny` is never reached here: the
    /// authorization gate already refused it. Page calls are exempt. An Ask needs an
    /// approval-capable `/events` viewer: no viewer refuses `approval_unavailable`/`page_absent`;
    /// only no-approval viewers (the 2.2.14+ read-only workbench, `approval_ui=0`) refuse
    /// `approval_unavailable`/`no_approval_surface` without creating a pending approval or waiting.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn policy_gate(
        &self,
        audit: &CallAudit<'_>,
        caller: Caller<'_>,
        resolution: &TxnResolution,
        arguments: &Map<String, Value>,
        subject: Option<Value>,
        control: &CallControl,
        call_deadline_ms: Option<u64>,
        authorize_ask: bool,
    ) -> Result<Option<Value>, Box<GateAnswer>> {
        if is_operator(audit.holder) {
            return Ok(subject);
        }
        let client_key = client_key(caller, audit.holder);
        let scope = match &client_key {
            Some(key) => {
                if let Some(client) = audit.client {
                    let label = match &client.version {
                        Some(version) => format!("{} {}", client.name, version),
                        None => client.name.clone(),
                    };
                    self.operator.policy.note_label(key, &label);
                }
                self.operator.policy.effective(key)
            }
            None => self.operator.policy.effective(""),
        };
        if policy::policy_action(audit.name, &scope, authorize_ask) == PolicyAction::Allow {
            return Ok(subject);
        }

        // Presence: no active local `/events` viewer means no page can decide.
        if !self.operator.presence.is_present() {
            return Err(self
                .refuse_gate(
                    audit,
                    resolution,
                    subject,
                    "ask",
                    "approval_unavailable",
                    "no local page is connected to decide this call; open the local page and retry",
                    "page_absent",
                    json!({ "retryable": true, "retry_after_ms": 1000, "approval_required": false }),
                )
                .await);
        }
        // Approval capability: a connected no-approval workbench viewer (`approval_ui=0`) cannot
        // decide an Ask; fail fast instead of parking a call nobody can answer until its TTL.
        if let Some(refusal) = self
            .no_approval_surface_refusal(audit, resolution, subject.clone())
            .await
        {
            return Err(refusal);
        }
        let now_ms = crate::http::now_ms();
        let Some(expires_at_ms) = approval::ttl_expires_at(now_ms, call_deadline_ms) else {
            return Err(self
                .refuse_gate(
                    audit,
                    resolution,
                    subject,
                    "ask",
                    "approval_unavailable",
                    "the call's remaining deadline is too short to wait for a page decision",
                    "deadline_too_short",
                    json!({ "retryable": false, "approval_required": false }),
                )
                .await);
        };
        let session_id = resolution
            .session
            .as_ref()
            .map(|session| session.as_str().to_owned())
            .or_else(|| audit.identity.session.map(str::to_owned));
        let session_kind = session_id
            .as_deref()
            .and_then(SessionId::parse)
            .map(|_| "terminal");
        let identity = audit.audit_identity();
        let spec = ApprovalSpec {
            tool: audit.name,
            args: arguments,
            args_summary: audit.args_summary,
            call: audit.trace,
            task_id: audit.task_id.as_ref().map(TaskId::as_str),
            session_id: session_id.as_deref(),
            session_kind,
            subject: ApprovalSubject {
                holder_kind: identity.holder_kind.unwrap_or("unknown"),
                holder_id: identity.holder_id.unwrap_or(""),
                credential_kind: identity.credential_kind.unwrap_or("unknown"),
                credential_id: identity.credential_id.unwrap_or(""),
                caller_device_id: identity.caller_device_id,
            },
            client_name: audit.client.map(|client| client.name.as_str()),
            client_version: audit.client.and_then(|client| client.version.as_deref()),
            expires_at_ms,
        };
        let mut handle = match self.operator.approvals.request(&spec, now_ms) {
            Ok(handle) => handle,
            Err(error) => {
                let (detail, retryable) = match error {
                    approval::RequestError::QueueFull => (
                        "too many pending approvals already wait on this device; retry shortly",
                        true,
                    ),
                    approval::RequestError::HolderLimit => (
                        "this AI client already has the maximum pending approvals; decide them first",
                        true,
                    ),
                    approval::RequestError::TaskLimit => (
                        "this task already has the maximum pending approvals; decide them first",
                        true,
                    ),
                };
                return Err(self
                    .refuse_gate(
                        audit,
                        resolution,
                        subject,
                        "ask",
                        "approval_unavailable",
                        detail,
                        error.cause(),
                        json!({ "retryable": retryable, "retry_after_ms": 1000, "approval_required": false }),
                    )
                    .await);
            }
        };
        self.operator
            .calls
            .set_approval(audit.trace, &handle.approval_id);
        // The pending object is page-only and never sent to the AI. If its audit row cannot be
        // written, the pending is cancelled and the call refused before anything waits.
        let requested = handle.facts.requested_row();
        if !events::emit(self.audit.as_ref(), self.bus.as_deref(), requested, now_ms).await {
            let _ =
                self.operator
                    .approvals
                    .cancel(&handle.approval_id, "audit_unavailable", now_ms);
            self.operator.calls.clear_approval(audit.trace);
            return Err(self
                .refuse_gate(
                    audit,
                    resolution,
                    subject,
                    "ask",
                    "approval_unavailable",
                    "the approval request could not be audited; the call was not sent for confirmation",
                    "audit_unavailable",
                    json!({ "retryable": true, "retry_after_ms": 1000, "approval_required": false }),
                )
                .await);
        }
        // Re-check presence and capability after insert: a page that closed (or the last capable
        // page closing while a no-approval viewer stays) cancels the pending before it can park.
        if let Some(refusal) = self
            .post_insert_surface_refusal(audit, resolution, subject.clone(), &handle.approval_id)
            .await
        {
            return Err(refusal);
        }
        let outcome = self.wait_for_approval(audit, &mut handle, control).await;
        self.operator.calls.clear_approval(audit.trace);
        match outcome {
            WaitOutcome::Allowed => {
                if let Err((cause, detail)) =
                    self.revalidate_allowed(audit, resolution, control)
                {
                    return Err(self
                        .refuse_gate(
                            audit,
                            resolution,
                            subject,
                            "ask",
                            "approval_cancelled",
                            &detail,
                            cause,
                            json!({ "retryable": false, "approval_required": false }),
                        )
                        .await);
                }
                Ok(subject)
            }
            WaitOutcome::Denied => Err(self
                .refuse_gate(
                    audit,
                    resolution,
                    subject,
                    "ask",
                    "approval_denied",
                    "the local operator denied this call; nothing ran",
                    "denied",
                    json!({ "retryable": false, "approval_required": false }),
                )
                .await),
            WaitOutcome::Expired => Err(self
                .refuse_gate(
                    audit,
                    resolution,
                    subject,
                    "ask",
                    "approval_expired",
                    "the approval window expired before the local operator decided; nothing ran",
                    "ttl",
                    json!({ "retryable": true, "retry_after_ms": 1000, "approval_required": false }),
                )
                .await),
            WaitOutcome::Cancelled(cause) => Err(self
                .refuse_gate(
                    audit,
                    resolution,
                    subject,
                    "ask",
                    "approval_cancelled",
                    "the call was cancelled before the local operator's decision could run it; nothing ran",
                    cause,
                    json!({ "retryable": false, "approval_required": false }),
                )
                .await),
        }
    }

    /// Wait for one pending approval's terminal state, bounded by its TTL and the call's
    /// cancellation control. Cancellation and expiry transitions are audited before refusing.
    async fn wait_for_approval(
        &self,
        _audit: &CallAudit<'_>,
        handle: &mut approval::ApprovalHandle,
        control: &CallControl,
    ) -> WaitOutcome {
        loop {
            let now_ms = crate::http::now_ms();
            if let Some(reason) = control.reason() {
                let (reason_word, cause) = match reason {
                    CancelReason::CallerDisconnected => {
                        (approval::REASON_CALLER_DISCONNECTED, "caller_disconnected")
                    }
                    CancelReason::CallerCancelled => {
                        (REASON_OPERATOR_CANCELLED, "operator_cancelled")
                    }
                    CancelReason::Deadline => ("deadline", "deadline"),
                };
                if let Some(change) =
                    self.operator
                        .approvals
                        .cancel(&handle.approval_id, reason_word, now_ms)
                {
                    let _ = self
                        .emit_approval_changes(std::slice::from_ref(&change), now_ms)
                        .await;
                }
                return WaitOutcome::Cancelled(cause);
            }
            let Some(view) = self.operator.approvals.state(&handle.approval_id) else {
                return WaitOutcome::Cancelled("unknown");
            };
            match view.state {
                ApprovalState::Pending => {
                    let remaining = handle.expires_at_ms.saturating_sub(now_ms);
                    if remaining <= 0 {
                        if let Some(change) =
                            self.operator.approvals.expire(&handle.approval_id, now_ms)
                        {
                            let _ = self
                                .emit_approval_changes(std::slice::from_ref(&change), now_ms)
                                .await;
                        }
                        continue;
                    }
                    let sleep = Duration::from_millis(remaining as u64);
                    tokio::select! {
                        _ = handle.changed() => {}
                        _ = tokio::time::sleep(sleep) => {}
                        _ = control.cancelled() => {}
                    }
                }
                ApprovalState::AllowedOnce => {
                    if view.cancel_pending {
                        return WaitOutcome::Cancelled("cancelled");
                    }
                    return WaitOutcome::Allowed;
                }
                ApprovalState::Denied => return WaitOutcome::Denied,
                ApprovalState::Expired => return WaitOutcome::Expired,
                ApprovalState::Cancelled => {
                    return WaitOutcome::Cancelled(view.reason.unwrap_or("cancelled"));
                }
            }
        }
        // Unreachable: the loop only exits through a return.
        #[allow(unreachable_code)]
        WaitOutcome::Cancelled("unknown")
    }

    /// Re-check everything the approval was granted for right before invoking: the caller must
    /// still be connected, the task still running and held by the same holder, the named session
    /// still usable and the transaction still working. Any failure refuses and nothing runs.
    fn revalidate_allowed(
        &self,
        audit: &CallAudit<'_>,
        resolution: &TxnResolution,
        control: &CallControl,
    ) -> Result<(), (&'static str, String)> {
        if let Some(reason) = control.reason() {
            return Err((
                reason.cause(),
                "the caller disconnected while the approval waited".to_owned(),
            ));
        }
        let holder = audit.holder;
        if let Some(task) = &resolution.task {
            let Some(current) = self.txns.task(&task.id) else {
                return Err(("task_unknown", "the task no longer exists".to_owned()));
            };
            if current.state.is_ended() {
                return Err((
                    "task_ended",
                    format!(
                        "the task ended ({}) while the approval waited",
                        current.state.as_str()
                    ),
                ));
            }
            if current.state == TaskState::HandedOver {
                return Err((
                    "handed_over",
                    "the operator took the task over while the approval waited".to_owned(),
                ));
            }
            if current.effective_holder() != holder {
                return Err((
                    "holder_changed",
                    "the task's holder changed while the approval waited".to_owned(),
                ));
            }
            if let Some(session) = resolution.session.as_ref() {
                if let Some(id) = SessionId::parse(session.as_str()) {
                    let owner = self.terminal.holder_of(&id);
                    let task_owns = current.sessions.contains_key(session.as_str());
                    if let Some(owner) = owner {
                        if owner != *holder && !task_owns {
                            return Err((
                                "session_not_owned",
                                "the session changed holder while the approval waited".to_owned(),
                            ));
                        }
                    }
                }
            }
        } else if let Some(session) = resolution.session.as_ref() {
            if let Some(id) = SessionId::parse(session.as_str()) {
                if let Some(owner) = self.terminal.holder_of(&id) {
                    if owner != *holder {
                        return Err((
                            "session_not_owned",
                            "the session changed holder while the approval waited".to_owned(),
                        ));
                    }
                }
            }
        }
        if let Some(txn) = &resolution.carried {
            match self.txns.get(txn) {
                Some(record) if record.is_working() => {}
                _ => {
                    return Err((
                        "txn_ended",
                        "the call's transaction is no longer working".to_owned(),
                    ))
                }
            }
        }
        Ok(())
    }

    // ── Operator read model and controls (local page routes only) ─────────────────────────────

    /// `GET /api/local/operator`: bounded boot/reconnect snapshot (never polled).
    pub(crate) fn operator_snapshot(&self, now_ms: i64) -> Value {
        let approvals = self.operator.approvals.list(None);
        let control = self.operator.control.snapshot_json();
        let mut tasks: Vec<Value> = self
            .txns
            .tasks()
            .into_iter()
            .filter(|task| !task.state.is_ended())
            .take(32)
            .map(|task| {
                let mut summary = task.summary_json();
                if let Some(handed) = &task.handed_to {
                    summary["handed_to"] = json!(handed.identity());
                    summary["handed_to_kind"] = json!(handed.kind.as_str());
                }
                summary
            })
            .collect();
        tasks.truncate(32);
        let in_flight: Vec<Value> = self
            .operator
            .calls
            .list()
            .iter()
            .map(in_flight_json)
            .collect();
        json!({
            "v": 1,
            "device_id": self.operator.device_id(),
            "at_ms": now_ms,
            "operator_paused": self.operator.control.is_operator_paused(),
            "control": control,
            "page_present": self.operator.presence.is_present(),
            "page_viewers": self.operator.presence.count(),
            "policy_revision": self.operator.policy.revision(),
            "pending_approvals": approvals["pending"],
            "recent_approvals": approvals["recent"],
            "in_flight": in_flight,
            "tasks": tasks,
            "limits": approvals["limits"],
        })
    }

    /// `POST /api/local/operator/pause`: pause/resume all AI work or one task. Page calls stay
    /// exempt; pausing cancels pending approvals (contract §6), in-flight calls finish by default.
    pub(crate) async fn operator_pause(
        &self,
        scope: &str,
        task_id: Option<&str>,
        paused: bool,
        reason: Option<&str>,
    ) -> Result<Value, OperatorError> {
        let now_ms = crate::http::now_ms();
        let reason = sanitize_reason(reason);
        match scope {
            "all" => {
                if task_id.is_some() {
                    return Err(OperatorError::new(
                        400,
                        "invalid_request",
                        "scope all takes no task_id",
                    ));
                }
                let (changed, now_paused, revision) =
                    self.operator.control.set_operator_paused(paused);
                let event = if paused {
                    "operator.paused"
                } else {
                    "operator.resumed"
                };
                let payload = json!({
                    "scope": "all",
                    "paused": now_paused,
                    "operator_paused": now_paused,
                    "revision": revision,
                    "reason": reason,
                    "at_ms": now_ms,
                });
                let row = EmittedRow::new(event, "local", self.operator.device_id(), payload);
                if !self.emit_operator(row, now_ms).await {
                    if changed {
                        let _ = self.operator.control.set_operator_paused(!paused);
                    }
                    return Err(audit_unavailable_error());
                }
                let mut approvals_cancelled = 0usize;
                if paused {
                    let changes = self
                        .operator
                        .approvals
                        .cancel_all("operator_paused", now_ms);
                    approvals_cancelled = changes.len();
                    let _ = self.emit_approval_changes(&changes, now_ms).await;
                }
                Ok(json!({
                    "v": 1,
                    "ok": true,
                    "scope": "all",
                    "paused": now_paused,
                    "changed": changed,
                    "operator_paused": now_paused,
                    "revision": revision,
                    "approvals_cancelled": approvals_cancelled,
                    "at_ms": now_ms,
                }))
            }
            "task" => {
                let Some(raw) = task_id else {
                    return Err(OperatorError::new(
                        400,
                        "invalid_request",
                        "scope task requires task_id",
                    ));
                };
                let Some(task_id) = TaskId::parse(raw) else {
                    return Err(OperatorError::new(
                        404,
                        "task_unknown",
                        "no task with that id exists on this device",
                    ));
                };
                let Some(task) = self.txns.task(&task_id) else {
                    return Err(OperatorError::new(
                        404,
                        "task_unknown",
                        "no task with that id exists on this device",
                    ));
                };
                if task.state.is_ended() {
                    return Err(OperatorError::new(
                        409,
                        "task_ended",
                        format!("the task already ended ({})", task.state.as_str()),
                    )
                    .with_extra(json!({ "state": task.state.as_str() })));
                }
                if task.state == TaskState::HandedOver {
                    return Err(OperatorError::new(
                        409,
                        "task_handed_over",
                        "the task is handed over to the operator; hand it back or end it",
                    )
                    .with_extra(json!({ "state": "handed_over" })));
                }
                let revision_before = self.operator.control.revision();
                let (changed, revision) =
                    self.operator.control.set_task_paused(raw, paused, now_ms);
                let store_result = self.txns.set_task_paused(&task_id, paused, now_ms);
                if let Err(error) = store_result {
                    if changed {
                        if paused {
                            self.operator.control.clear_task_paused(raw);
                        } else {
                            self.operator.control.set_task_paused(raw, true, now_ms);
                        }
                    }
                    let (status, code, extra) = task_error_status(&error);
                    return Err(OperatorError::new(
                        status,
                        code,
                        format!("the task's pause flag could not be updated ({code})"),
                    )
                    .with_extra(extra));
                }
                let event = if paused {
                    "operator.paused"
                } else {
                    "operator.resumed"
                };
                let payload = json!({
                    "scope": "task",
                    "task_id": raw,
                    "paused": paused,
                    "state": "running",
                    "operator_paused": self.operator.control.is_operator_paused(),
                    "revision": revision,
                    "reason": reason,
                    "at_ms": now_ms,
                });
                let row = EmittedRow::new(event, "local", self.operator.device_id(), payload);
                if !self.emit_operator(row, now_ms).await {
                    let _ = self.txns.set_task_paused(&task_id, task.paused, now_ms);
                    if changed {
                        if paused {
                            self.operator.control.clear_task_paused(raw);
                        } else {
                            self.operator.control.set_task_paused(raw, true, now_ms);
                        }
                    }
                    let _ = revision_before;
                    return Err(audit_unavailable_error());
                }
                let mut approvals_cancelled = 0usize;
                if paused {
                    let changes =
                        self.operator
                            .approvals
                            .cancel_task(raw, "operator_paused", now_ms);
                    approvals_cancelled = changes.len();
                    let _ = self.emit_approval_changes(&changes, now_ms).await;
                }
                let task = self.txns.task(&task_id);
                Ok(json!({
                    "v": 1,
                    "ok": true,
                    "scope": "task",
                    "task_id": raw,
                    "paused": paused,
                    "changed": changed,
                    "operator_paused": self.operator.control.is_operator_paused(),
                    "revision": revision,
                    "approvals_cancelled": approvals_cancelled,
                    "at_ms": now_ms,
                    "task": task.map(|task| task.summary_json()),
                }))
            }
            _ => Err(OperatorError::new(
                400,
                "invalid_request",
                "scope must be `all` or `task`",
            )),
        }
    }

    /// `POST /api/local/operator/calls/:trace/cancel`: cancel one in-flight call and its pending
    /// approval (the capability's `CallControl` observes it; runs.exec stops and ends `cancelled`).
    pub(crate) async fn operator_cancel_call(&self, trace: &str) -> Result<Value, OperatorError> {
        let trace = trace.trim();
        if trace.is_empty() || trace.len() > 128 {
            return Err(OperatorError::new(
                400,
                "invalid_request",
                "the call trace is not valid",
            ));
        }
        let now_ms = crate::http::now_ms();
        let Some(call) = self
            .operator
            .calls
            .cancel_trace(trace, CancelReason::CallerCancelled)
        else {
            return Err(OperatorError::new(
                404,
                "call_unknown",
                "no in-flight call with that trace exists on this device",
            ));
        };
        let changes =
            self.operator
                .approvals
                .cancel_trace(trace, REASON_OPERATOR_CANCELLED, now_ms);
        let approvals_cancelled = changes.len();
        let _ = self.emit_approval_changes(&changes, now_ms).await;
        Ok(json!({
            "v": 1,
            "ok": true,
            "trace": call.trace,
            "tool": call.tool,
            "task_id": call.task_id,
            "session_id": call.session_ids.first(),
            "cancelled": true,
            "approvals_cancelled": approvals_cancelled,
            "at_ms": now_ms,
        }))
    }

    /// `POST /api/local/operator/tasks/:id/takeover`: pause the task, cancel pending approvals and
    /// in-flight calls, drain ≤5 s (else 409 `calls_in_flight` with rollback), then atomically
    /// transfer the selected sessions and the task to `Holder::panel()` (`handed_over`).
    pub(crate) async fn operator_takeover(
        &self,
        raw_task_id: &str,
        sessions: Option<&[String]>,
    ) -> Result<Value, OperatorError> {
        let now_ms = crate::http::now_ms();
        let Some(task_id) = TaskId::parse(raw_task_id) else {
            return Err(OperatorError::new(
                404,
                "task_unknown",
                "no task with that id exists on this device",
            ));
        };
        let Some(_lock) = self.operator.try_task_lock(raw_task_id) else {
            return Err(handover_busy_error());
        };
        let Some(task) = self.txns.task(&task_id) else {
            return Err(OperatorError::new(
                404,
                "task_unknown",
                "no task with that id exists on this device",
            ));
        };
        if task.state.is_ended() {
            return Err(OperatorError::new(
                409,
                "task_ended",
                format!("the task already ended ({})", task.state.as_str()),
            )
            .with_extra(json!({ "state": task.state.as_str() })));
        }
        if task.state == TaskState::HandedOver {
            return Err(OperatorError::new(
                409,
                "task_handed_over",
                "the task is already handed over to the operator",
            )
            .with_extra(json!({ "state": "handed_over" })));
        }
        let selected = select_sessions(&task, sessions, raw_task_id)?;
        let selected_ids: Vec<String> = selected.iter().map(|session| session.id.clone()).collect();
        let handover_id = format!("hnd_{}", random_hex(16));

        // 1. Pause the task: new AI calls refuse `task_paused` while the transfer runs.
        self.pause_for_handover(&task, "takeover", now_ms).await?;
        // 2. `handover.started` is on disk before any cancellation side effect.
        let started = EmittedRow::new(
            "handover.started",
            "local",
            self.operator.device_id(),
            json!({
                "handover_id": handover_id,
                "task_id": task_id.as_str(),
                "mode": "takeover",
                "from": holder_facts(task.effective_holder()),
                "to": holder_facts(&Holder::panel()),
                "state": "running",
                "sessions": selected_ids,
                "at_ms": now_ms,
            }),
        );
        if !self.emit_operator(started, now_ms).await {
            self.rollback_handover_pause(&task_id, now_ms, "handover_aborted")
                .await;
            return Err(audit_unavailable_error());
        }

        // 3. Cancel pending approvals, then in-flight calls; drain up to 5 s.
        let cancelled =
            self.operator
                .approvals
                .cancel_task(raw_task_id, REASON_HANDED_OVER, now_ms);
        if !self.emit_approval_changes(&cancelled, now_ms).await {
            self.rollback_handover_pause(&task_id, now_ms, "handover_aborted")
                .await;
            return Err(audit_unavailable_error());
        }
        let _ = self
            .operator
            .calls
            .cancel_task(raw_task_id, CancelReason::CallerCancelled);
        let remaining = self
            .operator
            .calls
            .drain_task(raw_task_id, Duration::from_millis(TAKEOVER_DRAIN_MS))
            .await;
        if !remaining.is_empty() {
            self.rollback_handover_pause(&task_id, now_ms, "handover_refused")
                .await;
            let calls: Vec<Value> = remaining
                .iter()
                .map(InFlightSummary::conflict_json)
                .collect();
            let refused = EmittedRow::new(
                "handover.refused",
                "local",
                self.operator.device_id(),
                json!({
                    "handover_id": handover_id,
                    "task_id": task_id.as_str(),
                    "mode": "takeover",
                    "reason": "calls_in_flight",
                    "calls": calls,
                    "at_ms": now_ms,
                }),
            );
            let _ = self.emit_operator(refused, now_ms).await;
            return Err(OperatorError::new(
                409,
                "calls_in_flight",
                "in-flight calls did not stop within 5 s; nothing was transferred — cancel them or retry",
            )
            .with_extra(json!({ "handover_id": handover_id, "calls": calls })));
        }

        // 4. Resolve the transfer against the live registries; any mismatch rolls back cleanly.
        let current = self.txns.task(&task_id).ok_or_else(|| {
            OperatorError::new(404, "task_unknown", "the task disappeared during takeover")
        })?;
        let from_holder = current.effective_holder().clone();
        let to_facts = holder_facts(&Holder::panel());
        let mut transfers: Vec<(Option<SessionId>, Value, Value)> = Vec::new();
        let mut browser_targets: Vec<String> = Vec::new();
        for session in &selected {
            let (sid_opt, from_facts) = match session.kind {
                "terminal" => {
                    let Some(sid) = SessionId::parse(&session.id) else {
                        return Err(self
                            .abort_handover(&task_id, &handover_id, now_ms, "session_gone")
                            .await);
                    };
                    match self.terminal.holder_of(&sid) {
                        Some(owner) if owner == from_holder => (Some(sid), holder_facts(&owner)),
                        _ => {
                            return Err(self
                                .abort_handover(&task_id, &handover_id, now_ms, "session_gone")
                                .await)
                        }
                    }
                }
                "browser" => {
                    // A task's browser page is handed over only when its live ownership row still
                    // names the task and the outgoing holder: the transfer then really moves the
                    // page to `panel`, so the AI and legacy-txn calls are refused afterwards.
                    let Some(target) = session.id.strip_prefix("browser:") else {
                        return Err(self
                            .abort_handover(&task_id, &handover_id, now_ms, "session_gone")
                            .await);
                    };
                    match self.browser.owner_of(target) {
                        Some(owner)
                            if owner.holder == from_holder
                                && owner.task.as_ref() == Some(&task_id) =>
                        {
                            browser_targets.push(target.to_owned());
                            (None, holder_facts(&owner.holder))
                        }
                        _ => {
                            return Err(self
                                .abort_handover(&task_id, &handover_id, now_ms, "session_gone")
                                .await)
                        }
                    }
                }
                "run" => (None, holder_facts(&from_holder)),
                _ => {
                    return Err(self
                        .abort_handover(&task_id, &handover_id, now_ms, "session_gone")
                        .await)
                }
            };
            transfers.push((sid_opt, from_facts, to_facts.clone()));
        }
        let session_rows: Vec<Value> = selected
            .iter()
            .zip(transfers.iter())
            .map(|(session, (_, from, to))| {
                json!({
                    "session_id": session.id,
                    "kind": session.kind,
                    "from": from,
                    "to": to,
                })
            })
            .collect();
        let from_task = holder_facts(&from_holder);

        // 5. `handover` audit row on disk before the atomic transfer; the event follows it.
        let handover = EmittedRow::new(
            "handover",
            "local",
            self.operator.device_id(),
            json!({
                "handover_id": handover_id,
                "task_id": task_id.as_str(),
                "mode": "takeover",
                "from": from_task,
                "to": to_facts,
                "state": "handed_over",
                "sessions": session_rows,
                "handed_over_at_ms": now_ms,
                "at_ms": now_ms,
            }),
        );
        if !events::write_audit_only(self.audit.as_ref(), &handover, now_ms).await {
            self.rollback_handover_pause(&task_id, now_ms, "handover_aborted")
                .await;
            return Err(audit_unavailable_error());
        }

        // 6. Atomic transfer: terminal holder swaps are synchronous, then the task store marks
        //    the task `handed_over` under its lock; no await separates the two steps.
        let mut swapped: Vec<(SessionId, Holder)> = Vec::new();
        for (sid, _from, _) in &transfers {
            let Some(sid) = sid else { continue };
            let Some(owner) = self.terminal.holder_of(sid) else {
                for (changed, previous) in swapped.iter().rev() {
                    self.terminal.set_holder(changed, previous);
                }
                return Err(self
                    .abort_handover(&task_id, &handover_id, now_ms, "session_gone")
                    .await);
            };
            if self.terminal.set_holder(sid, &Holder::panel()) {
                swapped.push((sid.clone(), owner));
            } else {
                for (changed, previous) in swapped.iter().rev() {
                    self.terminal.set_holder(changed, previous);
                }
                return Err(self
                    .abort_handover(&task_id, &handover_id, now_ms, "session_gone")
                    .await);
            }
        }
        // Browser page ownership moves with the task: the same atomic step (synchronous, under
        // the ownership lock) takes the pages from the AI holder so no AI or legacy-txn call can
        // drive them while the operator holds the task.
        let mut moved_browsers: Vec<String> = Vec::new();
        for target in &browser_targets {
            if self
                .browser
                .transfer_owner(target, &Holder::panel(), Some(&task_id))
            {
                moved_browsers.push(target.clone());
            } else {
                for target in moved_browsers.iter().rev() {
                    self.browser
                        .transfer_owner(target, &from_holder, Some(&task_id));
                }
                for (changed, previous) in swapped.iter().rev() {
                    self.terminal.set_holder(changed, previous);
                }
                return Err(self
                    .abort_handover(&task_id, &handover_id, now_ms, "session_gone")
                    .await);
            }
        }
        let handover_result = if take_handover_failure(task_id.as_str()) {
            // Failpoint: the AI ended the task in the pause/drain -> handover window.
            Err(crate::txns::TaskError::Ended {
                state: TaskState::Aborted,
            })
        } else {
            self.txns.handover_task(&task_id, &Holder::panel(), now_ms)
        };
        let updated = match handover_result {
            Ok(updated) => updated,
            Err(error) => {
                for target in moved_browsers.iter().rev() {
                    self.browser
                        .transfer_owner(target, &from_holder, Some(&task_id));
                }
                for (changed, previous) in swapped.iter().rev() {
                    self.terminal.set_holder(changed, previous);
                }
                let (status, code, extra) = task_error_status(&error);
                self.rollback_handover_pause(&task_id, now_ms, "handover_refused")
                    .await;
                // The write-ahead `handover` row is matched by a refusal row, so a reader can
                // tell this takeover aborted (no `task.handed_over` row or event follows).
                self.emit_handover_refused(&task_id, &handover_id, now_ms, code)
                    .await;
                return Err(OperatorError::new(
                    status,
                    code,
                    "the task could not be handed over; unchanged (no partial transfer)",
                )
                .with_extra(extra));
            }
        };
        // 7. Publish the handover event and the `task.handed_over` audit/journal rows.
        let _ = events::publish_event(self.bus.as_deref(), &handover);
        let handed_over = EmittedRow::new(
            "task.handed_over",
            "local",
            self.operator.device_id(),
            json!({
                "task_id": task_id.as_str(),
                "handover_id": handover_id,
                "state": "handed_over",
                "handed_to": "panel",
                "from": from_task,
                "sessions": selected_ids,
                "handed_over_at_ms": now_ms,
                "at_ms": now_ms,
            }),
        );
        let _ = self.emit_operator(handed_over, now_ms).await;
        Ok(json!({
            "v": 1,
            "ok": true,
            "handover_id": handover_id,
            "task_id": task_id.as_str(),
            "state": "handed_over",
            "handed_to": "panel",
            "sessions": session_rows,
            "handed_over_at_ms": now_ms,
            "task": updated.status_json(),
        }))
    }

    /// Pause a task for takeover/end (mirrors the flag into the task store) and write
    /// `operator.paused` with `reason` before any side effect. Answers `Err` (with the pause
    /// rolled back) when the audit row cannot be written.
    async fn pause_for_handover(
        &self,
        task: &Task,
        reason: &str,
        now_ms: i64,
    ) -> Result<(), OperatorError> {
        let (_, revision) = self
            .operator
            .control
            .set_task_paused(task.id.as_str(), true, now_ms);
        let store = self.txns.set_task_paused(&task.id, true, now_ms);
        if let Err(error) = store {
            self.operator.control.clear_task_paused(task.id.as_str());
            let (status, code, extra) = task_error_status(&error);
            return Err(OperatorError::new(
                status,
                code,
                "the task could not be paused for handover",
            )
            .with_extra(extra));
        }
        let row = EmittedRow::new(
            "operator.paused",
            "local",
            self.operator.device_id(),
            json!({
                "scope": "task",
                "task_id": task.id.as_str(),
                "paused": true,
                "state": "running",
                "operator_paused": self.operator.control.is_operator_paused(),
                "revision": revision,
                "reason": reason,
                "at_ms": now_ms,
            }),
        );
        if !self.emit_operator(row, now_ms).await {
            let _ = self.txns.set_task_paused(&task.id, false, now_ms);
            self.operator.control.clear_task_paused(task.id.as_str());
            return Err(audit_unavailable_error());
        }
        Ok(())
    }

    /// Undo a takeover pause: clear both pause mirrors and emit `operator.resumed`.
    async fn rollback_handover_pause(&self, task_id: &TaskId, now_ms: i64, reason: &str) {
        self.operator.control.clear_task_paused(task_id.as_str());
        let _ = self.txns.set_task_paused(task_id, false, now_ms);
        let row = EmittedRow::new(
            "operator.resumed",
            "local",
            self.operator.device_id(),
            json!({
                "scope": "task",
                "task_id": task_id.as_str(),
                "paused": false,
                "state": "running",
                "operator_paused": self.operator.control.is_operator_paused(),
                "revision": self.operator.control.revision(),
                "reason": reason,
                "at_ms": now_ms,
            }),
        );
        let _ = self.emit_operator(row, now_ms).await;
    }

    /// Append the refusal counterpart of a write-ahead `handover` row (event + audit through
    /// `emit_operator`): every aborted takeover ends with `handover.refused` naming the cause.
    async fn emit_handover_refused(
        &self,
        task_id: &TaskId,
        handover_id: &str,
        now_ms: i64,
        reason: &str,
    ) {
        let refused = EmittedRow::new(
            "handover.refused",
            "local",
            self.operator.device_id(),
            json!({
                "handover_id": handover_id,
                "task_id": task_id.as_str(),
                "mode": "takeover",
                "reason": reason,
                "at_ms": now_ms,
            }),
        );
        let _ = self.emit_operator(refused, now_ms).await;
    }

    /// Abort a takeover after the pause was set (a session vanished mid-transfer): roll back the
    /// pause, record `handover.refused` and answer 409.
    async fn abort_handover(
        &self,
        task_id: &TaskId,
        handover_id: &str,
        now_ms: i64,
        reason: &str,
    ) -> OperatorError {
        self.rollback_handover_pause(task_id, now_ms, "handover_refused")
            .await;
        self.emit_handover_refused(task_id, handover_id, now_ms, reason)
            .await;
        OperatorError::new(
            409,
            "no_handover_sessions",
            "a selected session is no longer live or no longer held by the AI; nothing was transferred",
        )
        .with_extra(json!({ "handover_id": handover_id }))
    }

    /// `POST /api/local/operator/tasks/:id/handback`: return the handed-over sessions to the AI
    /// holder and resume the task (`running`). Only while `handed_over`; page-only.
    pub(crate) async fn operator_handback(
        &self,
        raw_task_id: &str,
        sessions: Option<&[String]>,
    ) -> Result<Value, OperatorError> {
        let now_ms = crate::http::now_ms();
        let Some(task_id) = TaskId::parse(raw_task_id) else {
            return Err(OperatorError::new(
                404,
                "task_unknown",
                "no task with that id exists on this device",
            ));
        };
        let Some(_lock) = self.operator.try_task_lock(raw_task_id) else {
            return Err(handover_busy_error());
        };
        let Some(task) = self.txns.task(&task_id) else {
            return Err(OperatorError::new(
                404,
                "task_unknown",
                "no task with that id exists on this device",
            ));
        };
        if task.state.is_ended() {
            return Err(OperatorError::new(
                409,
                "task_ended",
                format!("the task already ended ({})", task.state.as_str()),
            )
            .with_extra(json!({ "state": task.state.as_str() })));
        }
        if task.state != TaskState::HandedOver {
            return Err(OperatorError::new(
                409,
                "task_not_handed_over",
                "the task is not handed over to the operator; nothing to hand back",
            )
            .with_extra(json!({ "state": task.state.as_str() })));
        }
        let selected = select_sessions(&task, sessions, raw_task_id)?;
        let ai_holder = task.by.clone();
        // Every selected session must currently be in the operator's hands.
        let mut terminals: Vec<(SessionId, Holder)> = Vec::new();
        let mut browsers: Vec<String> = Vec::new();
        for session in &selected {
            if session.kind == "terminal" {
                let Some(sid) = SessionId::parse(&session.id) else {
                    return Err(session_not_held_error());
                };
                match self.terminal.holder_of(&sid) {
                    Some(owner) if owner == Holder::panel() => terminals.push((sid, owner)),
                    _ => return Err(session_not_held_error()),
                }
            } else if session.kind == "browser" {
                let Some(target) = session.id.strip_prefix("browser:") else {
                    return Err(session_not_held_error());
                };
                match self.browser.owner_of(target) {
                    Some(owner)
                        if owner.holder == Holder::panel()
                            && owner.task.as_ref() == Some(&task_id) =>
                    {
                        browsers.push(target.to_owned());
                    }
                    _ => return Err(session_not_held_error()),
                }
            }
        }
        let handover_id = format!("hnd_{}", random_hex(16));
        let ai_facts = holder_facts(&ai_holder);
        let panel_facts = holder_facts(&Holder::panel());
        let session_rows: Vec<Value> = selected
            .iter()
            .map(|session| {
                json!({
                    "session_id": session.id,
                    "kind": session.kind,
                    "holder": ai_facts,
                })
            })
            .collect();
        let handover = EmittedRow::new(
            "handover",
            "local",
            self.operator.device_id(),
            json!({
                "handover_id": handover_id,
                "task_id": task_id.as_str(),
                "mode": "handback",
                "from": panel_facts,
                "to": ai_facts,
                "state": "running",
                "sessions": selected.iter().map(|session| json!({
                    "session_id": session.id,
                    "kind": session.kind,
                    "from": panel_facts,
                    "to": ai_facts,
                })).collect::<Vec<_>>(),
                "at_ms": now_ms,
            }),
        );
        // Atomic return: terminal holders go back to the AI holder synchronously, then the task
        // store resumes the task under its lock. The `handover` audit row is written only after
        // every transfer succeeded, so a late failure cannot leave a false handback row.
        let mut swapped: Vec<(SessionId, Holder)> = Vec::new();
        for (sid, owner) in &terminals {
            if self.terminal.set_holder(sid, &ai_holder) {
                swapped.push((sid.clone(), owner.clone()));
            } else {
                for (changed, previous) in swapped.iter().rev() {
                    self.terminal.set_holder(changed, previous);
                }
                return Err(session_not_held_error());
            }
        }
        // Browser pages the operator held go back to the AI holder with the task; pages the
        // operator left unselected stay panel-held and remain unusable by the AI.
        let mut moved_browsers: Vec<String> = Vec::new();
        for target in &browsers {
            if self
                .browser
                .transfer_owner(target, &ai_holder, Some(&task_id))
            {
                moved_browsers.push(target.clone());
            } else {
                for target in moved_browsers.iter().rev() {
                    self.browser
                        .transfer_owner(target, &Holder::panel(), Some(&task_id));
                }
                for (changed, previous) in swapped.iter().rev() {
                    self.terminal.set_holder(changed, previous);
                }
                return Err(session_not_held_error());
            }
        }
        let updated = match self.txns.handback_task(&task_id, now_ms) {
            Ok(updated) => updated,
            Err(error) => {
                for target in moved_browsers.iter().rev() {
                    self.browser
                        .transfer_owner(target, &Holder::panel(), Some(&task_id));
                }
                for (changed, previous) in swapped.iter().rev() {
                    self.terminal.set_holder(changed, previous);
                }
                let (status, code, extra) = task_error_status(&error);
                return Err(OperatorError::new(
                    status,
                    code,
                    "the task could not be handed back; unchanged",
                )
                .with_extra(extra));
            }
        };
        if !events::write_audit_only(self.audit.as_ref(), &handover, now_ms).await {
            // The audit log is not writable: undo the transfer and put the task back in the
            // operator's hands, so the failed request changed nothing durable.
            for target in moved_browsers.iter().rev() {
                self.browser
                    .transfer_owner(target, &Holder::panel(), Some(&task_id));
            }
            for (changed, previous) in swapped.iter().rev() {
                self.terminal.set_holder(changed, previous);
            }
            let _ = self.txns.handover_task(&task_id, &Holder::panel(), now_ms);
            return Err(audit_unavailable_error());
        }
        self.operator.control.clear_task_paused(raw_task_id);
        let _ = events::publish_event(self.bus.as_deref(), &handover);
        let handback = EmittedRow::new(
            "task.handback",
            "local",
            self.operator.device_id(),
            json!({
                "task_id": task_id.as_str(),
                "handover_id": handover_id,
                "state": "running",
                "held_by": ai_facts,
                "sessions": selected.iter().map(|session| session.id.clone()).collect::<Vec<_>>(),
                "at_ms": now_ms,
            }),
        );
        let _ = self.emit_operator(handback, now_ms).await;
        Ok(json!({
            "v": 1,
            "ok": true,
            "handover_id": handover_id,
            "task_id": task_id.as_str(),
            "state": "running",
            "sessions": session_rows,
            "task": updated.status_json(),
        }))
    }

    /// `POST /api/local/operator/tasks/:id/end`: pause, cancel/drain in-flight work, keep the
    /// terminal sessions with the operator, close the task's browser pages, end the task
    /// (`completed`/`aborted`) and write `task.ended_by_operator`.
    pub(crate) async fn operator_end(
        &self,
        raw_task_id: &str,
        outcome: &str,
        reason: Option<&str>,
    ) -> Result<Value, OperatorError> {
        let now_ms = crate::http::now_ms();
        let Some(task_id) = TaskId::parse(raw_task_id) else {
            return Err(OperatorError::new(
                404,
                "task_unknown",
                "no task with that id exists on this device",
            ));
        };
        let state = match outcome {
            "completed" => TaskState::Completed,
            "aborted" => TaskState::Aborted,
            _ => {
                return Err(OperatorError::new(
                    400,
                    "invalid_request",
                    "outcome must be `completed` or `aborted`",
                ))
            }
        };
        let reason = sanitize_reason(reason);
        let Some(_lock) = self.operator.try_task_lock(raw_task_id) else {
            return Err(handover_busy_error());
        };
        let Some(task) = self.txns.task(&task_id) else {
            return Err(OperatorError::new(
                404,
                "task_unknown",
                "no task with that id exists on this device",
            ));
        };
        if task.state.is_ended() {
            return Err(OperatorError::new(
                409,
                "task_ended",
                format!("the task already ended ({})", task.state.as_str()),
            )
            .with_extra(json!({ "state": task.state.as_str() })));
        }
        let was_paused = task.paused || self.operator.control.is_task_paused(raw_task_id);
        if task.state == TaskState::Running && !was_paused {
            return Err(OperatorError::new(
                409,
                "task_not_paused",
                "pause the task before ending it, or take it over first",
            )
            .with_extra(json!({ "state": "running" })));
        }
        let handover_id = format!("hnd_{}", random_hex(16));
        if !was_paused {
            self.pause_for_handover(&task, "operator_end", now_ms)
                .await?;
        }
        let cancelled = self
            .operator
            .approvals
            .cancel_task(raw_task_id, REASON_TASK_ENDED, now_ms);
        let _ = self.emit_approval_changes(&cancelled, now_ms).await;
        let _ = self
            .operator
            .calls
            .cancel_task(raw_task_id, CancelReason::CallerCancelled);
        let remaining = self
            .operator
            .calls
            .drain_task(raw_task_id, Duration::from_millis(TAKEOVER_DRAIN_MS))
            .await;
        if !remaining.is_empty() {
            if !was_paused {
                self.rollback_handover_pause(&task_id, now_ms, "operator_end_refused")
                    .await;
            }
            let calls: Vec<Value> = remaining
                .iter()
                .map(InFlightSummary::conflict_json)
                .collect();
            return Err(OperatorError::new(
                409,
                "calls_in_flight",
                "in-flight calls did not stop within 5 s; the task was not ended — cancel them or retry",
            )
            .with_extra(json!({ "calls": calls })));
        }
        let current = self.txns.task(&task_id).ok_or_else(|| {
            OperatorError::new(404, "task_unknown", "the task disappeared while ending")
        })?;
        // Terminal sessions stay live with the operator; browser pages close on task end. The
        // holder swap is deferred until after the audit row and the task end commit: a failed
        // audit or a refused end must leave every session exactly where the AI left it.
        let mut terminal_ids: Vec<String> = Vec::new();
        let mut swap_terminals: Vec<SessionId> = Vec::new();
        for session in current.sessions.values() {
            if session.state != "open" {
                continue;
            }
            match session.kind {
                "terminal" => {
                    if let Some(sid) = SessionId::parse(&session.id) {
                        if self.terminal.holder_of(&sid) != Some(Holder::panel()) {
                            swap_terminals.push(sid);
                        }
                        terminal_ids.push(session.id.clone());
                    }
                }
                "browser" => {}
                _ => {}
            }
        }
        let ended_row = EmittedRow::new(
            "task.ended_by_operator",
            "local",
            self.operator.device_id(),
            json!({
                "task_id": task_id.as_str(),
                "handover_id": handover_id,
                "state": state.as_str(),
                "outcome": outcome,
                "ended_by": holder_facts(&Holder::panel()),
                "reason": reason,
                "sessions": terminal_ids,
                "at_ms": now_ms,
            }),
        );
        // Write-ahead intent row: if the end commit below fails, `task.end_refused` is appended
        // as its refusal counterpart (the committed outcome is `task.ended` + the event).
        if !events::write_audit_only(self.audit.as_ref(), &ended_row, now_ms).await {
            if !was_paused {
                self.rollback_handover_pause(&task_id, now_ms, "operator_end_aborted")
                    .await;
            }
            return Err(audit_unavailable_error());
        }
        let end_result = if take_end_failure(task_id.as_str()) {
            // Failpoint: a late end failure after the write-ahead row (e.g. the AI ended the task
            // in the pause/drain -> end window, or the task ended underneath us).
            Err(crate::txns::TaskError::NotOwned)
        } else {
            self.txns
                .end_task_by_operator(&task_id, state, reason.as_deref(), now_ms)
        };
        let updated = match end_result {
            Ok(updated) => updated,
            Err(error) => {
                // The write-ahead row is on disk, but no session or pause state has moved: the
                // task and its sessions stay consistent for a retry. Put back the pause we
                // added, then append the refusal counterpart of the end row.
                if !was_paused {
                    self.rollback_handover_pause(&task_id, now_ms, "operator_end_refused")
                        .await;
                }
                let (status, code, extra) = task_error_status(&error);
                let refused = EmittedRow::new(
                    "task.end_refused",
                    "local",
                    self.operator.device_id(),
                    json!({
                        "task_id": task_id.as_str(),
                        "handover_id": handover_id,
                        "state": state.as_str(),
                        "outcome": outcome,
                        "ended_by": holder_facts(&Holder::panel()),
                        "cause": code,
                        "requested_reason": reason,
                        "at_ms": now_ms,
                    }),
                );
                let _ = self.emit_operator(refused, now_ms).await;
                return Err(OperatorError::new(
                    status,
                    code,
                    "the task could not be ended; sessions and pause state are unchanged",
                )
                .with_extra(extra));
            }
        };
        self.operator.control.clear_task_paused(raw_task_id);
        // The task is ended and the audit row committed: move the terminal sessions it kept
        // live into the operator's hands, then close its browser pages. A page that closes (or
        // was already gone) is marked closed and announced; a close failure leaves its session
        // open and is reported honestly in the answer rather than claimed closed.
        for sid in &swap_terminals {
            self.terminal.set_holder(sid, &Holder::panel());
        }
        let browser_pages = self
            .close_task_browser_sessions(
                &task_id,
                &Holder::panel(),
                false,
                None,
                None,
                "task.ended_by_operator",
            )
            .await;
        let task_json = self
            .txns
            .task(&task_id)
            .map(|task| task.status_json())
            .unwrap_or_else(|| updated.status_json());
        let browser_pages_json = browser_pages.to_json();
        let _ = events::publish_event(self.bus.as_deref(), &ended_row);
        Ok(json!({
            "v": 1,
            "ok": true,
            "task_id": task_id.as_str(),
            "state": updated.state.as_str(),
            "outcome": outcome,
            "reason": reason,
            "ended_at_ms": updated.ended_at_ms,
            "browser_pages_closed": browser_pages.closed,
            "browser_pages": browser_pages_json,
            "terminal_sessions": terminal_ids,
            "task": task_json,
        }))
    }

    /// `POST /api/local/operator/tasks/clear-tests`: remove ended release/acceptance probe tasks
    /// from this boot's retained task list and audit `operator.tasks_cleared`.
    ///
    /// Only `origin=api` tasks that are already ended and whose client is the release probe
    /// (`Summrise Release Probe …`), whose title starts with `Release`, or whose title is an
    /// `R-3 … probe`, are removed. Running tasks, operator work and automatic-task records stay
    /// untouched. The task's audit rows and its transaction record are kept; only the page-facing
    /// task record and its recent call cards go.
    pub(crate) async fn operator_clear_test_tasks(&self) -> Result<Value, OperatorError> {
        let now_ms = crate::http::now_ms();
        let tasks = self.txns.tasks();
        let probes: Vec<&Task> = tasks.iter().filter(|task| is_test_task(task)).collect();
        let kept_running = probes.iter().filter(|task| !task.state.is_ended()).count();
        let ids: Vec<TaskId> = probes
            .iter()
            .filter(|task| task.state.is_ended())
            .map(|task| task.id.clone())
            .collect();
        let row = EmittedRow::new(
            "operator.tasks_cleared",
            "local",
            self.operator.device_id(),
            json!({
                "count": ids.len(),
                "task_ids": ids.iter().map(|id| id.as_str()).collect::<Vec<_>>(),
                "kept_running": kept_running,
                "at_ms": now_ms,
            }),
        );
        if !self.emit_operator(row, now_ms).await {
            return Err(audit_unavailable_error());
        }
        let cleared = self.txns.remove_ended_tasks(&ids);
        self.calls.remove_tasks(&cleared);
        Ok(json!({
            "v": 1,
            "ok": true,
            "cleared": cleared.len(),
            "task_ids": cleared.iter().map(|id| id.as_str()).collect::<Vec<_>>(),
            "kept_running": kept_running,
            "at_ms": now_ms,
        }))
    }
}

/// Whether a task is a release/acceptance probe: an explicit (`api`) task with the release probe
/// client, a title starting with `Release`, or an `R-3 … probe` title. The clear route may remove
/// only the ended ones; a running probe is counted and kept.
fn is_test_task(task: &Task) -> bool {
    if task.origin != TaskOrigin::Api {
        return false;
    }
    if task
        .client
        .as_ref()
        .is_some_and(|client| client.name.starts_with("Summrise Release Probe"))
    {
        return true;
    }
    let title = task.title.trim();
    title.starts_with("Release")
        || (title.starts_with("R-3 ") && title.to_ascii_lowercase().contains("probe"))
}

/// The approval wait's terminal outcome.
enum WaitOutcome {
    Allowed,
    Denied,
    Expired,
    Cancelled(&'static str),
}

fn in_flight_json(call: &InFlightSummary) -> Value {
    json!({
        "trace": call.trace,
        "tool": call.tool,
        "task_id": call.task_id,
        "session_ids": call.session_ids,
        "holder_kind": call.holder_kind,
        "elapsed_ms": call.elapsed_ms,
        "approval_id": call.approval_id,
    })
}

pub(super) fn audit_unavailable_error() -> OperatorError {
    OperatorError::new(
        503,
        "audit_unavailable",
        "the audit log is not writable; the operator action was not applied",
    )
}

fn handover_busy_error() -> OperatorError {
    OperatorError::new(
        409,
        "handover_busy",
        "another handover, handback or end for this task is in progress; retry shortly",
    )
}

fn session_not_held_error() -> OperatorError {
    OperatorError::new(
        409,
        "session_not_held_by_operator",
        "a selected session is not live in the operator's hands; nothing was handed back",
    )
}

impl DeviceServer {
    /// The one stateful `/mcp` disconnect hook (D10): a closed session or an abandoned request
    /// stream cancels its in-flight calls (and with them their pending approvals) and marks each
    /// affected running task `ai_detached` + `task.detached`. No auto-retry: the same holder
    /// resumes via `_meta.task` / `task.status` / `task.list` / a task-bound call, which clears
    /// the flag and publishes `task.attached`.
    pub(crate) async fn operator_session_gone(&self, sid: &str, cause: &str) {
        let Some(closed) = self.operator.calls.session_gone(sid) else {
            return;
        };
        // First reason wins: a call already cancelled by the operator keeps its reason; the rest
        // observe caller disconnect and finish `cancelled` with the structured answer.
        for control in &closed.controls {
            control.cancel(CancelReason::CallerDisconnected);
        }
        let mut tasks: Vec<(TaskId, Option<String>)> = Vec::new();
        if let Some(task) = closed.current_task.as_deref().and_then(TaskId::parse) {
            tasks.push((task, None));
        }
        for (task_id, trace) in &closed.in_flight {
            if let Some(task) = task_id.as_deref().and_then(TaskId::parse) {
                tasks.push((task, Some(trace.clone())));
            }
        }
        detach_running_tasks(self, tasks, cause).await;
    }

    /// R1/R3: one abandoned request-wise stream. Only that request's call is cancelled; a
    /// sibling call on the same session keeps running, and the task is detached only when this
    /// was the session's last in-flight call (and the cancel was not already an explicit one).
    pub(crate) async fn operator_request_stream_gone(
        &self,
        sid: &str,
        rid: &str,
        is_call: bool,
        cause: &str,
    ) {
        let Some(gone) = self.operator.calls.request_gone(sid, rid, is_call) else {
            return;
        };
        gone.control.cancel(CancelReason::CallerDisconnected);
        if gone.already_cancelled || !gone.last_call_on_session {
            return;
        }
        let mut tasks: Vec<(TaskId, Option<String>)> = Vec::new();
        if let Some(task) = gone.current_task.as_deref().and_then(TaskId::parse) {
            tasks.push((task, None));
        }
        for (task_id, trace) in &gone.in_flight {
            if let Some(task) = task_id.as_deref().and_then(TaskId::parse) {
                tasks.push((task, Some(trace.clone())));
            }
        }
        detach_running_tasks(self, tasks, cause).await;
    }
}

async fn detach_running_tasks(
    server: &DeviceServer,
    mut tasks: Vec<(TaskId, Option<String>)>,
    cause: &str,
) {
    // R5: a lost stateful `/mcp` connection detaches every live non-operator task owned by the
    // same holder, not only the connection's current and in-flight tasks. The local `/mcp` AI
    // holder is `install`; operator-held (panel/console) tasks are never touched here.
    let holder = tasks
        .iter()
        .find_map(|(id, _)| server.txns.task(id).map(|task| task.by))
        .unwrap_or_else(Holder::install);
    let operator_holder = matches!(
        holder.kind,
        summrise_core::HolderKind::Panel | summrise_core::HolderKind::Console
    );
    if !operator_holder {
        for task in server.txns.tasks() {
            if task.is_running() && task.by == holder && task.handed_to.is_none() {
                tasks.push((task.id.clone(), None));
            }
        }
    }
    tasks.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
    tasks.dedup_by(|a, b| a.0 == b.0);
    for (task, trace) in tasks {
        mark_task_detached(server, &task, trace.as_deref(), cause).await;
    }
}

/// The one disconnect hook for the stateful `/mcp` door: cancel in-flight work and pending
/// approvals of a closed connection, then mark each affected running task `ai_detached` and
/// publish `task.detached`. Never auto-retries; the same holder resumes via `_meta.task` /
/// `task.list` / `task.status` / `task.begin.key`.
pub(crate) async fn mark_task_detached(
    server: &DeviceServer,
    task_id: &TaskId,
    trace: Option<&str>,
    cause: &str,
) {
    let now_ms = crate::http::now_ms();
    let Some(prior) = server.txns.task(task_id) else {
        return;
    };
    // R7: idempotent and attributed to the AI holder whose connection went away. A task already
    // detached (e.g. two streams of one session both reporting) does not emit a second row, and
    // the row names the holder/caller and `mcp` door rather than the operator's page.
    if !prior.is_running() || prior.ai_detached {
        return;
    }
    let actor = prior.by.identity();
    let Some(updated) = server.txns.mark_task_detached(task_id, now_ms) else {
        return;
    };
    if !updated.is_running() {
        return;
    }
    let payload = json!({
        "task_id": task_id.as_str(),
        "state": updated.state.as_str(),
        "title": updated.title,
        "ai_detached": true,
        "detached_at_ms": now_ms,
        "cause": cause,
        "at_ms": now_ms,
    });
    let row = EmittedRow::new(
        "task.detached",
        "local",
        server.operator.device_id(),
        payload.clone(),
    )
    .with_trace(trace)
    .with_actor(&actor, json!({ "door": "mcp" }));
    let _ = events::emit(server.audit.as_ref(), server.bus.as_deref(), row, now_ms).await;
}

/// R6: a fresh `/mcp` initialize by the same holder resumes its detached running tasks (the AI
/// reconnected): clear `ai_detached` and announce `task.attached` for each.
pub(crate) fn attach_holder_tasks(server: &DeviceServer, holder: &Holder, trace: Option<&str>) {
    let now = crate::http::now_ms();
    for task in server.txns.tasks() {
        if task.ai_detached && task.is_running() && task.effective_holder() == holder {
            if let Some(updated) = server.txns.mark_task_attached(&task.id, now) {
                publish_task_attached(server, &updated, trace);
            }
        }
    }
}

// ── Test failure injection for late operator-action failures (M2) ─────────────────────────────
// One-shot, task-scoped failpoints used by the operator tests to force the post-write-ahead
// failure branches (the AI ending the task in the pause/drain → handover/end window). They are
// compiled out of non-test builds.

#[cfg(test)]
static TEST_END_FAILURE_TASK: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
#[cfg(test)]
static TEST_HANDOVER_FAILURE_TASK: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Force the next `operator_end` of `task_id` to fail at the task-end commit, after its
/// write-ahead `task.ended_by_operator` row was written.
#[cfg(test)]
pub(crate) fn force_end_failure_for(task_id: &str) {
    *TEST_END_FAILURE_TASK
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = Some(task_id.to_owned());
}

/// Force the next takeover of `task_id` to fail at `handover_task`, after the write-ahead
/// `handover` row and the terminal/browser transfers.
#[cfg(test)]
pub(crate) fn force_handover_failure_for(task_id: &str) {
    *TEST_HANDOVER_FAILURE_TASK
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = Some(task_id.to_owned());
}

#[cfg(test)]
fn take_end_failure(task_id: &str) -> bool {
    let mut guard = TEST_END_FAILURE_TASK
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if guard.as_deref() == Some(task_id) {
        guard.take();
        true
    } else {
        false
    }
}

#[cfg(test)]
fn take_handover_failure(task_id: &str) -> bool {
    let mut guard = TEST_HANDOVER_FAILURE_TASK
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if guard.as_deref() == Some(task_id) {
        guard.take();
        true
    } else {
        false
    }
}

#[cfg(not(test))]
fn take_end_failure(_task_id: &str) -> bool {
    false
}

#[cfg(not(test))]
fn take_handover_failure(_task_id: &str) -> bool {
    false
}

/// Publish `task.attached` when the same holder resumes a detached task (called by scope
/// resolution on a task-bound call).
pub(crate) fn publish_task_attached(server: &DeviceServer, task: &Task, trace: Option<&str>) {
    let now_ms = crate::http::now_ms();
    let payload = json!({
        "task_id": task.id.as_str(),
        "state": task.state.as_str(),
        "title": task.title,
        "ai_detached": false,
        "attached_at_ms": now_ms,
        "at_ms": now_ms,
    });
    let _ = events::publish(
        server.bus.as_deref(),
        "task.attached",
        Some(json!({ "door": "mcp" })),
        trace,
        payload,
    );
}

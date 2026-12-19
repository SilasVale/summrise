//! Pending approvals: exact effective arguments stored server-side, salted binding, TTL, caps,
//! single-use transitions and cancellation.
//!
//! A pending approval is process memory only (never serialized); its audit rows and journal events
//! are the durable record. Arguments are kept beside the binding so an `allow_once` decision can
//! replay the **same** call; the page decision body carries only `{"decision": ...}`, so there is no
//! client-supplied argument or replay route. The binding hash is salted per process so a prefix in
//! the audit log is not an offline argument-guessing oracle.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use rand_core::{OsRng, RngCore};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::operator::events::EmittedRow;
use crate::operator::policy;

/// Caps (process-wide pending, per holder, per task) and the recent ring.
pub(crate) const MAX_PENDING: usize = 32;
pub(crate) const MAX_PENDING_PER_HOLDER: usize = 4;
pub(crate) const MAX_PENDING_PER_TASK: usize = 4;
/// Recent terminal decisions the list endpoint keeps.
pub(crate) const MAX_RECENT: usize = 32;
/// Longest TTL any approval gets (the contract's 60 s cap).
pub(crate) const TTL_MAX_MS: i64 = 60_000;
/// Safety margin subtracted from a framed call's deadline.
pub(crate) const TTL_MARGIN_MS: i64 = 250;
/// Below this remaining budget no pending approval is created (`approval_unavailable`).
pub(crate) const MIN_TTL_MS: i64 = 500;
/// Decision rate limit: 10 decisions per second per process.
pub(crate) const DECISIONS_PER_SECOND: usize = 10;

/// The closed cancellation / expiry reasons carried in audit rows and error data.
pub(crate) const REASON_PAGE_CLOSED: &str = "page_closed";
pub(crate) const REASON_CALLER_DISCONNECTED: &str = "caller_disconnected";
pub(crate) const REASON_TASK_ENDED: &str = "task_ended";
pub(crate) const REASON_HANDED_OVER: &str = "handed_over";
pub(crate) const REASON_OPERATOR_CANCELLED: &str = "operator_cancelled";

/// The closed approval state machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ApprovalState {
    Pending,
    AllowedOnce,
    Denied,
    Expired,
    Cancelled,
}

impl ApprovalState {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            ApprovalState::Pending => "pending",
            ApprovalState::AllowedOnce => "allowed_once",
            ApprovalState::Denied => "denied",
            ApprovalState::Expired => "expired",
            ApprovalState::Cancelled => "cancelled",
        }
    }
}

/// The one decision body the page sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    AllowOnce,
    Deny,
}

impl Decision {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Decision::AllowOnce => "allow_once",
            Decision::Deny => "deny",
        }
    }

    pub(crate) fn state(self) -> ApprovalState {
        match self {
            Decision::AllowOnce => ApprovalState::AllowedOnce,
            Decision::Deny => ApprovalState::Denied,
        }
    }
}

/// The closed facts of one approval (no argument payload, no secret).
#[derive(Clone, Debug)]
pub(crate) struct ApprovalFacts {
    pub(crate) approval_id: String,
    pub(crate) device_id: String,
    pub(crate) tool: String,
    pub(crate) args_summary: Option<String>,
    pub(crate) call: String,
    pub(crate) task_id: Option<String>,
    pub(crate) session_id: Option<String>,
    pub(crate) session_kind: Option<String>,
    pub(crate) holder_kind: String,
    pub(crate) holder_id: String,
    pub(crate) credential_kind: String,
    pub(crate) credential_id: String,
    pub(crate) caller_device_id: Option<String>,
    pub(crate) client_name: Option<String>,
    pub(crate) client_version: Option<String>,
    pub(crate) binding: String,
    pub(crate) created_at_ms: i64,
    pub(crate) expires_at_ms: i64,
}

impl ApprovalFacts {
    fn holder_json(&self) -> Value {
        json!({ "kind": self.holder_kind, "id": self.holder_id })
    }

    fn credential_json(&self) -> Value {
        json!({ "kind": self.credential_kind, "id": self.credential_id })
    }

    fn client_json(&self) -> Option<Value> {
        self.client_name.as_ref().map(|name| {
            let mut client = json!({ "name": name });
            if let Some(version) = &self.client_version {
                client["version"] = json!(version);
            }
            client
        })
    }

    fn base_payload(&self, mut payload: Value) -> Value {
        let object = payload
            .as_object_mut()
            .expect("the base payload is an object");
        object.insert("approval_id".to_owned(), json!(self.approval_id));
        object.insert("device_id".to_owned(), json!(self.device_id));
        object.insert("tool".to_owned(), json!(self.tool));
        object.insert("call".to_owned(), json!(self.call));
        if let Some(summary) = &self.args_summary {
            object.insert("args_summary".to_owned(), json!(summary));
        }
        if let Some(task_id) = &self.task_id {
            object.insert("task_id".to_owned(), json!(task_id));
        }
        if let Some(session_id) = &self.session_id {
            object.insert("session_id".to_owned(), json!(session_id));
        }
        if let Some(session_kind) = &self.session_kind {
            object.insert("session_kind".to_owned(), json!(session_kind));
        }
        object.insert("holder".to_owned(), self.holder_json());
        object.insert("credential".to_owned(), self.credential_json());
        if let Some(caller) = &self.caller_device_id {
            object.insert("caller_device_id".to_owned(), json!(caller));
        }
        if let Some(client) = self.client_json() {
            object.insert("client".to_owned(), client);
        }
        object.insert("binding".to_owned(), json!(self.binding));
        object.insert("created_at_ms".to_owned(), json!(self.created_at_ms));
        object.insert("expires_at_ms".to_owned(), json!(self.expires_at_ms));
        payload
    }

    /// The pending object `GET /api/local/approvals` serves.
    pub(crate) fn pending_json(&self) -> Value {
        self.base_payload(json!({ "state": "pending" }))
    }

    /// The `approval.requested` audit row / journal event.
    pub(crate) fn requested_row(&self) -> EmittedRow {
        let payload = self.base_payload(json!({ "state": "pending" }));
        EmittedRow::new("approval.requested", "local", &self.device_id, payload)
            .with_trace(Some(&self.call))
    }

    fn recent_json(
        &self,
        state: ApprovalState,
        decision: &str,
        reason: Option<&str>,
        decided_at_ms: i64,
    ) -> Value {
        let mut payload = json!({
            "approval_id": self.approval_id,
            "state": state.as_str(),
            "decision": decision,
            "tool": self.tool,
            "call": self.call,
            "holder": self.holder_json(),
            "credential": self.credential_json(),
            "created_at_ms": self.created_at_ms,
            "expires_at_ms": self.expires_at_ms,
            "decided_at_ms": decided_at_ms,
        });
        let object = payload.as_object_mut().expect("object");
        if let Some(reason) = reason {
            object.insert("reason".to_owned(), json!(reason));
        }
        if let Some(summary) = &self.args_summary {
            object.insert("args_summary".to_owned(), json!(summary));
        }
        if let Some(task_id) = &self.task_id {
            object.insert("task_id".to_owned(), json!(task_id));
        }
        if let Some(session_id) = &self.session_id {
            object.insert("session_id".to_owned(), json!(session_id));
        }
        if let Some(client) = self.client_json() {
            object.insert("client".to_owned(), client);
        }
        payload
    }
}

/// One terminal transition returned by the registry so the caller audits/publishes it.
#[derive(Clone, Debug)]
pub(crate) struct ApprovalChange {
    pub(crate) facts: ApprovalFacts,
    pub(crate) state: ApprovalState,
    /// `allow_once`, `deny`, `expired` or `cancelled`.
    pub(crate) decision: &'static str,
    pub(crate) reason: Option<&'static str>,
    pub(crate) decided_at_ms: i64,
}

impl ApprovalChange {
    /// The `approval.decided` audit row / journal event for this transition.
    pub(crate) fn decided_row(&self) -> EmittedRow {
        let mut payload = self
            .facts
            .base_payload(json!({ "state": self.state.as_str(), "decision": self.decision }));
        let object = payload.as_object_mut().expect("object");
        object.insert("decided_at_ms".to_owned(), json!(self.decided_at_ms));
        if let Some(reason) = self.reason {
            object.insert("reason".to_owned(), json!(reason));
        }
        EmittedRow::new("approval.decided", "local", &self.facts.device_id, payload)
            .with_trace(Some(&self.facts.call))
    }
}

/// Who/what one approval request is about.
#[derive(Clone, Debug)]
pub(crate) struct ApprovalSubject<'a> {
    pub(crate) holder_kind: &'a str,
    pub(crate) holder_id: &'a str,
    pub(crate) credential_kind: &'a str,
    pub(crate) credential_id: &'a str,
    pub(crate) caller_device_id: Option<&'a str>,
}

/// The inputs one pending approval is built from (the call gate supplies them; the arguments are
/// the exact effective arguments stored server-side).
pub(crate) struct ApprovalSpec<'a> {
    pub(crate) tool: &'a str,
    pub(crate) args: &'a Map<String, Value>,
    pub(crate) args_summary: Option<&'a str>,
    pub(crate) call: &'a str,
    pub(crate) task_id: Option<&'a str>,
    pub(crate) session_id: Option<&'a str>,
    pub(crate) session_kind: Option<&'a str>,
    pub(crate) subject: ApprovalSubject<'a>,
    pub(crate) client_name: Option<&'a str>,
    pub(crate) client_version: Option<&'a str>,
    pub(crate) expires_at_ms: i64,
}

/// Why a pending approval could not be created.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RequestError {
    QueueFull,
    HolderLimit,
    TaskLimit,
}

impl RequestError {
    pub(crate) fn cause(self) -> &'static str {
        match self {
            RequestError::QueueFull => "queue_full",
            RequestError::HolderLimit => "holder_limit",
            RequestError::TaskLimit => "task_limit",
        }
    }
}

/// A page decision refusal: closed code, HTTP status and the entry's current state.
#[derive(Clone, Debug)]
pub(crate) struct DecideFailure {
    pub(crate) http: u16,
    pub(crate) code: &'static str,
    pub(crate) message: String,
    pub(crate) state: Option<ApprovalState>,
    pub(crate) retry_after_ms: Option<u64>,
    /// Set when the claim itself transitioned the entry (TTL expiry), so the caller audits it.
    pub(crate) transition: Option<ApprovalChange>,
}

impl DecideFailure {
    fn new(http: u16, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            http,
            code,
            message: message.into(),
            state: None,
            retry_after_ms: None,
            transition: None,
        }
    }

    fn state(mut self, state: ApprovalState) -> Self {
        self.state = Some(state);
        self
    }
}

/// A claimed decision: the entry is reserved under the lock while the caller writes its audit row.
#[derive(Clone, Debug)]
pub(crate) struct ClaimedDecision {
    pub(crate) approval_id: String,
    pub(crate) decision: Decision,
    pub(crate) facts: ApprovalFacts,
    pub(crate) claimed_at_ms: i64,
}

/// The waiter's read of one approval entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ApprovalView {
    pub(crate) state: ApprovalState,
    /// A cancellation arrived while the operator's decision was being audited/committed: the
    /// waiter must not invoke.
    pub(crate) cancel_pending: bool,
    /// Why the entry was cancelled (closed reason), when it was.
    pub(crate) reason: Option<&'static str>,
}

/// A pending approval handle returned to the waiting call.
#[derive(Debug)]
pub(crate) struct ApprovalHandle {
    pub(crate) approval_id: String,
    pub(crate) expires_at_ms: i64,
    /// The immutable facts of this pending entry; the waiter rebuilds its audit rows from them
    /// (so cancellation/expiry rows carry the same binding and never include arguments).
    pub(crate) facts: ApprovalFacts,
    wake: tokio::sync::watch::Receiver<u64>,
}

impl ApprovalHandle {
    /// Wait until this approval's state changes (any transition bumps the watch value).
    pub(crate) async fn changed(&mut self) {
        if self.wake.changed().await.is_err() {
            // The entry was dropped; park long enough for the caller to observe control/timeout.
            std::future::pending::<()>().await;
        }
    }
}

struct Entry {
    facts: ApprovalFacts,
    state: ApprovalState,
    decision: Option<&'static str>,
    cancel_reason: Option<&'static str>,
    decided_at_ms: Option<i64>,
    /// The operator's decision is claimed and its audit row is being written.
    deciding: bool,
    /// Cancellation arrived while `deciding`: the waiter must not invoke even if the decision is
    /// committed as `allowed_once`.
    cancel_pending: bool,
    wake: tokio::sync::watch::Sender<u64>,
}

struct Inner {
    entries: HashMap<String, Entry>,
    order: Vec<String>,
    recent: VecDeque<Value>,
    decision_times: VecDeque<i64>,
}

/// The process-wide pending-approval registry.
pub(crate) struct ApprovalRegistry {
    device_id: String,
    salt: [u8; 32],
    inner: Mutex<Inner>,
}

impl ApprovalRegistry {
    pub(crate) fn new(device_id: String) -> Self {
        let mut salt = [0u8; 32];
        OsRng.fill_bytes(&mut salt);
        Self {
            device_id,
            salt,
            inner: Mutex::new(Inner {
                entries: HashMap::new(),
                order: Vec::new(),
                recent: VecDeque::new(),
                decision_times: VecDeque::new(),
            }),
        }
    }

    pub(crate) fn device_id(&self) -> &str {
        &self.device_id
    }

    pub(crate) fn pending_count(&self) -> usize {
        self.lock()
            .entries
            .values()
            .filter(|entry| entry.state == ApprovalState::Pending)
            .count()
    }

    /// Create one pending approval with the exact arguments and binding. Refuses at the caps
    /// (32 pending, 4 per holder, 4 per task); a pending expiry is never negative.
    pub(crate) fn request(
        &self,
        spec: &ApprovalSpec<'_>,
        now_ms: i64,
    ) -> Result<ApprovalHandle, RequestError> {
        let mut inner = self.lock();
        let mut pending = 0usize;
        let mut holder_pending = 0usize;
        let mut task_pending = 0usize;
        for entry in inner.entries.values() {
            if entry.state != ApprovalState::Pending {
                continue;
            }
            pending += 1;
            if entry.facts.holder_kind == spec.subject.holder_kind
                && entry.facts.holder_id == spec.subject.holder_id
            {
                holder_pending += 1;
            }
            if let (Some(entry_task), Some(task)) = (&entry.facts.task_id, spec.task_id) {
                if entry_task == task {
                    task_pending += 1;
                }
            }
        }
        if pending >= MAX_PENDING {
            return Err(RequestError::QueueFull);
        }
        if holder_pending >= MAX_PENDING_PER_HOLDER {
            return Err(RequestError::HolderLimit);
        }
        if spec.task_id.is_some() && task_pending >= MAX_PENDING_PER_TASK {
            return Err(RequestError::TaskLimit);
        }
        let approval_id = loop {
            let mut random = [0u8; 16];
            OsRng.fill_bytes(&mut random);
            let id = format!("apr_{}", hex(&random));
            if !inner.entries.contains_key(&id) {
                break id;
            }
        };
        let binding = binding_hash(&self.salt, &self.device_id, spec, now_ms);
        let facts = ApprovalFacts {
            approval_id: approval_id.clone(),
            device_id: self.device_id.clone(),
            tool: spec.tool.to_owned(),
            args_summary: spec.args_summary.map(str::to_owned),
            call: spec.call.to_owned(),
            task_id: spec.task_id.map(str::to_owned),
            session_id: spec.session_id.map(str::to_owned),
            session_kind: spec.session_kind.map(str::to_owned),
            holder_kind: spec.subject.holder_kind.to_owned(),
            holder_id: spec.subject.holder_id.to_owned(),
            credential_kind: spec.subject.credential_kind.to_owned(),
            credential_id: spec.subject.credential_id.to_owned(),
            caller_device_id: spec.subject.caller_device_id.map(str::to_owned),
            client_name: spec.client_name.map(str::to_owned),
            client_version: spec.client_version.map(str::to_owned),
            binding,
            created_at_ms: now_ms,
            expires_at_ms: spec.expires_at_ms,
        };
        let (wake, receiver) = tokio::sync::watch::channel(0u64);
        let approval_id_for_handle = approval_id.clone();
        inner.entries.insert(
            approval_id.clone(),
            Entry {
                facts,
                state: ApprovalState::Pending,
                decision: None,
                cancel_reason: None,
                decided_at_ms: None,
                deciding: false,
                cancel_pending: false,
                wake,
            },
        );
        inner.order.push(approval_id);
        self.prune(&mut inner);
        let handle_facts = inner
            .entries
            .get(&approval_id_for_handle)
            .expect("just inserted")
            .facts
            .clone();
        Ok(ApprovalHandle {
            approval_id: approval_id_for_handle,
            expires_at_ms: spec.expires_at_ms,
            facts: handle_facts,
            wake: receiver,
        })
    }

    /// The current state of one entry (the waiter's read).
    pub(crate) fn state(&self, approval_id: &str) -> Option<ApprovalView> {
        let inner = self.lock();
        inner.entries.get(approval_id).map(|entry| ApprovalView {
            state: entry.state,
            cancel_pending: entry.cancel_pending,
            reason: entry.cancel_reason,
        })
    }

    /// The entry's expires-at (for a waiter that needs to arm the TTL after a wake).
    pub(crate) fn expires_at_ms(&self, approval_id: &str) -> Option<i64> {
        self.lock()
            .entries
            .get(approval_id)
            .map(|entry| entry.facts.expires_at_ms)
    }

    /// The `GET /api/local/approvals` lists: pending objects (optionally filtered to `task_id`)
    /// and bounded recent terminal decisions.
    pub(crate) fn list(&self, task_id: Option<&str>) -> Value {
        let inner = self.lock();
        let mut pending: Vec<&Entry> = inner
            .entries
            .values()
            .filter(|entry| entry.state == ApprovalState::Pending)
            .filter(|entry| {
                task_id.is_none_or(|wanted| entry.facts.task_id.as_deref() == Some(wanted))
            })
            .collect();
        pending.sort_by(|left, right| {
            left.facts
                .created_at_ms
                .cmp(&right.facts.created_at_ms)
                .then_with(|| left.facts.approval_id.cmp(&right.facts.approval_id))
        });
        let pending: Vec<Value> = pending
            .into_iter()
            .map(|entry| entry.facts.pending_json())
            .collect();
        let recent: Vec<Value> = inner
            .recent
            .iter()
            .filter(|row| {
                task_id
                    .is_none_or(|wanted| row.get("task_id").and_then(Value::as_str) == Some(wanted))
            })
            .cloned()
            .collect();
        json!({
            "pending": pending,
            "recent": recent,
            "limits": policy::limits_json(),
        })
    }

    /// Claim one page decision: rate-limit, validate state/TTL, reserve the entry. The caller
    /// writes the decision's audit row before [`Self::finish_decision`] commits and wakes the
    /// waiter (or [`Self::abort_decision`] if the audit could not be written).
    pub(crate) fn claim_decision(
        &self,
        approval_id: &str,
        decision: Decision,
        now_ms: i64,
    ) -> Result<ClaimedDecision, DecideFailure> {
        let mut inner = self.lock();
        while let Some(oldest) = inner.decision_times.front().copied() {
            if now_ms.saturating_sub(oldest) >= 1_000 {
                inner.decision_times.pop_front();
            } else {
                break;
            }
        }
        if inner.decision_times.len() >= DECISIONS_PER_SECOND {
            let oldest = inner.decision_times.front().copied().unwrap_or(now_ms);
            let retry = 1_000u64.saturating_sub(now_ms.saturating_sub(oldest).max(0) as u64);
            let mut failure = DecideFailure::new(
                429,
                "rate_limited",
                "too many approval decisions; wait briefly and retry",
            );
            failure.retry_after_ms = Some(retry.max(1));
            return Err(failure);
        }
        let Some(entry) = inner.entries.get_mut(approval_id) else {
            return Err(DecideFailure::new(
                404,
                "approval_unknown",
                "no approval with that id exists on this device",
            ));
        };
        if entry.state == ApprovalState::Pending
            && !entry.deciding
            && now_ms >= entry.facts.expires_at_ms
        {
            entry.state = ApprovalState::Expired;
            entry.decision = Some("expired");
            entry.decided_at_ms = Some(now_ms);
            let wake = entry.wake.clone();
            let change = change_of(entry, now_ms);
            let recent = entry
                .facts
                .recent_json(ApprovalState::Expired, "expired", None, now_ms);
            inner.recent.push_back(recent);
            while inner.recent.len() > MAX_RECENT {
                inner.recent.pop_front();
            }
            let _ = wake.send_modify(|value| *value = value.wrapping_add(1));
            return Err(DecideFailure {
                state: Some(ApprovalState::Expired),
                transition: Some(change),
                ..DecideFailure::new(
                    409,
                    "approval_expired",
                    "this approval expired before a decision was made",
                )
            });
        }
        match entry.state {
            ApprovalState::Pending => {}
            ApprovalState::Expired => {
                return Err(DecideFailure::new(
                    409,
                    "approval_expired",
                    "this approval expired before a decision was made",
                )
                .state(ApprovalState::Expired))
            }
            ApprovalState::Cancelled => {
                return Err(DecideFailure::new(
                    409,
                    "approval_cancelled",
                    "this approval was cancelled; nothing ran",
                )
                .state(ApprovalState::Cancelled))
            }
            state => {
                return Err(DecideFailure::new(
                    409,
                    "approval_not_pending",
                    "this approval has already been decided",
                )
                .state(state))
            }
        }
        if entry.deciding {
            return Err(DecideFailure::new(
                409,
                "approval_not_pending",
                "another decision for this approval is being recorded",
            )
            .state(ApprovalState::Pending));
        }
        entry.deciding = true;
        let facts = entry.facts.clone();
        inner.decision_times.push_back(now_ms);
        Ok(ClaimedDecision {
            approval_id: approval_id.to_owned(),
            decision,
            facts,
            claimed_at_ms: now_ms,
        })
    }

    /// Commit a claimed decision and wake the waiter. Answers the transition for the event row.
    pub(crate) fn finish_decision(
        &self,
        claimed: &ClaimedDecision,
        now_ms: i64,
    ) -> Result<ApprovalChange, DecideFailure> {
        let mut inner = self.lock();
        let Some(entry) = inner.entries.get_mut(&claimed.approval_id) else {
            return Err(DecideFailure::new(
                409,
                "approval_not_pending",
                "this approval is no longer pending",
            ));
        };
        entry.deciding = false;
        entry.state = claimed.decision.state();
        entry.decision = Some(claimed.decision.as_str());
        entry.decided_at_ms = Some(now_ms);
        let wake = entry.wake.clone();
        let change = ApprovalChange {
            facts: entry.facts.clone(),
            state: entry.state,
            decision: claimed.decision.as_str(),
            reason: None,
            decided_at_ms: now_ms,
        };
        let recent = entry
            .facts
            .recent_json(change.state, change.decision, None, now_ms);
        inner.recent.push_back(recent);
        while inner.recent.len() > MAX_RECENT {
            inner.recent.pop_front();
        }
        let _ = wake.send_modify(|value| *value = value.wrapping_add(1));
        Ok(change)
    }

    /// Roll back a claimed decision whose audit row could not be written: the entry stays pending
    /// (unless a cancellation waited for it, in which case it becomes cancelled and is returned
    /// for the caller to audit as a cancelled transition).
    pub(crate) fn abort_decision(&self, approval_id: &str, now_ms: i64) -> Option<ApprovalChange> {
        let mut inner = self.lock();
        let entry = inner.entries.get_mut(approval_id)?;
        entry.deciding = false;
        if !entry.cancel_pending || entry.state != ApprovalState::Pending {
            return None;
        }
        entry.cancel_pending = false;
        entry.state = ApprovalState::Cancelled;
        entry.decision = Some("cancelled");
        entry.cancel_reason = Some(REASON_OPERATOR_CANCELLED);
        entry.decided_at_ms = Some(now_ms);
        let wake = entry.wake.clone();
        let change = change_of(entry, now_ms);
        let recent = entry.facts.recent_json(
            ApprovalState::Cancelled,
            "cancelled",
            Some(REASON_OPERATOR_CANCELLED),
            now_ms,
        );
        inner.recent.push_back(recent);
        while inner.recent.len() > MAX_RECENT {
            inner.recent.pop_front();
        }
        let _ = wake.send_modify(|value| *value = value.wrapping_add(1));
        Some(change)
    }

    /// TTL expiry of one pending entry (the waiter calls this at its deadline). A pending entry
    /// claimed for a decision is left to that decision; a terminal entry answers `None`.
    pub(crate) fn expire(&self, approval_id: &str, now_ms: i64) -> Option<ApprovalChange> {
        let mut inner = self.lock();
        let entry = inner.entries.get_mut(approval_id)?;
        if entry.state != ApprovalState::Pending || entry.deciding {
            return None;
        }
        if now_ms < entry.facts.expires_at_ms {
            return None;
        }
        entry.state = ApprovalState::Expired;
        entry.decision = Some("expired");
        entry.decided_at_ms = Some(now_ms);
        let wake = entry.wake.clone();
        let change = change_of(entry, now_ms);
        let recent = entry
            .facts
            .recent_json(ApprovalState::Expired, "expired", None, now_ms);
        inner.recent.push_back(recent);
        while inner.recent.len() > MAX_RECENT {
            inner.recent.pop_front();
        }
        let _ = wake.send_modify(|value| *value = value.wrapping_add(1));
        Some(change)
    }

    /// Cancel one pending approval. A decision already claimed is not overridden: the entry is
    /// marked `cancel_pending` so the waiter refuses even if the decision commits as allow.
    pub(crate) fn cancel(
        &self,
        approval_id: &str,
        reason: &'static str,
        now_ms: i64,
    ) -> Option<ApprovalChange> {
        let mut inner = self.lock();
        let entry = inner.entries.get_mut(approval_id)?;
        if entry.state != ApprovalState::Pending {
            return None;
        }
        if entry.deciding {
            entry.cancel_pending = true;
            return None;
        }
        let change = terminate_cancelled(entry, reason, now_ms);
        push_recent_by_id(&mut inner, approval_id);
        Some(change)
    }

    /// Cancel every pending approval of one call trace (operator cancel / caller disconnect).
    pub(crate) fn cancel_trace(
        &self,
        trace: &str,
        reason: &'static str,
        now_ms: i64,
    ) -> Vec<ApprovalChange> {
        let mut inner = self.lock();
        let ids: Vec<String> = inner
            .entries
            .values()
            .filter(|entry| entry.facts.call == trace && entry.state == ApprovalState::Pending)
            .map(|entry| entry.facts.approval_id.clone())
            .collect();
        let mut changes = Vec::new();
        for id in ids {
            if let Some(entry) = inner.entries.get_mut(&id) {
                if entry.state == ApprovalState::Pending && !entry.deciding {
                    let change = terminate_cancelled(entry, reason, now_ms);
                    changes.push(change);
                    push_recent_by_id(&mut inner, &id);
                } else if entry.state == ApprovalState::Pending {
                    entry.cancel_pending = true;
                }
            }
        }
        changes
    }

    /// Cancel every pending approval of one task (task end / handover / takeover).
    pub(crate) fn cancel_task(
        &self,
        task_id: &str,
        reason: &'static str,
        now_ms: i64,
    ) -> Vec<ApprovalChange> {
        let mut inner = self.lock();
        let ids: Vec<String> = inner
            .entries
            .values()
            .filter(|entry| {
                entry.facts.task_id.as_deref() == Some(task_id)
                    && entry.state == ApprovalState::Pending
            })
            .map(|entry| entry.facts.approval_id.clone())
            .collect();
        let mut changes = Vec::new();
        for id in ids {
            if let Some(entry) = inner.entries.get_mut(&id) {
                if entry.state == ApprovalState::Pending && !entry.deciding {
                    let change = terminate_cancelled(entry, reason, now_ms);
                    changes.push(change);
                    push_recent_by_id(&mut inner, &id);
                } else if entry.state == ApprovalState::Pending {
                    entry.cancel_pending = true;
                }
            }
        }
        changes
    }

    /// Cancel every pending approval (the last local page connection closed).
    pub(crate) fn cancel_all(&self, reason: &'static str, now_ms: i64) -> Vec<ApprovalChange> {
        let mut inner = self.lock();
        let ids: Vec<String> = inner
            .entries
            .values()
            .filter(|entry| entry.state == ApprovalState::Pending)
            .map(|entry| entry.facts.approval_id.clone())
            .collect();
        let mut changes = Vec::new();
        for id in ids {
            if let Some(entry) = inner.entries.get_mut(&id) {
                if entry.state == ApprovalState::Pending && !entry.deciding {
                    let change = terminate_cancelled(entry, reason, now_ms);
                    changes.push(change);
                    push_recent_by_id(&mut inner, &id);
                } else if entry.state == ApprovalState::Pending {
                    entry.cancel_pending = true;
                }
            }
        }
        changes
    }

    /// Drop terminal entries beyond the recent window so the map cannot grow without bound.
    fn prune(&self, inner: &mut Inner) {
        let terminal = inner
            .entries
            .values()
            .filter(|entry| entry.state != ApprovalState::Pending)
            .count();
        if terminal <= MAX_RECENT * 2 {
            return;
        }
        let mut removable: Vec<(i64, String)> = inner
            .entries
            .values()
            .filter(|entry| entry.state != ApprovalState::Pending)
            .map(|entry| {
                (
                    entry.decided_at_ms.unwrap_or(entry.facts.created_at_ms),
                    entry.facts.approval_id.clone(),
                )
            })
            .collect();
        removable.sort();
        let drop_count = removable.len().saturating_sub(MAX_RECENT);
        for (_, id) in removable.into_iter().take(drop_count) {
            inner.entries.remove(&id);
            inner.order.retain(|existing| existing != &id);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

/// The waiver TTL: `min(now + 60 s, call deadline - 250 ms)`. A remaining budget under 500 ms
/// refuses with `approval_unavailable` before any pending is created.
pub(crate) fn ttl_expires_at(now_ms: i64, call_deadline_ms: Option<u64>) -> Option<i64> {
    let cap = now_ms.saturating_add(TTL_MAX_MS);
    let expires = match call_deadline_ms {
        Some(deadline) => {
            let deadline = i64::try_from(deadline).unwrap_or(i64::MAX);
            cap.min(deadline.saturating_sub(TTL_MARGIN_MS))
        }
        None => cap,
    };
    if expires.saturating_sub(now_ms) < MIN_TTL_MS {
        None
    } else if expires <= now_ms {
        None
    } else {
        Some(expires)
    }
}

/// Push the terminal record of one entry (looked up by id) onto the bounded recent ring. The
/// record is built first so the entries and ring borrows never overlap.
fn push_recent_by_id(inner: &mut Inner, approval_id: &str) {
    let Some(entry) = inner.entries.get(approval_id) else {
        return;
    };
    let record = entry.facts.recent_json(
        entry.state,
        entry.decision.unwrap_or("cancelled"),
        entry.cancel_reason,
        entry.decided_at_ms.unwrap_or(entry.facts.created_at_ms),
    );
    inner.recent.push_back(record);
    while inner.recent.len() > MAX_RECENT {
        inner.recent.pop_front();
    }
}

/// Mark one pending entry cancelled and answer its change; the caller pushes `recent`.
fn terminate_cancelled(entry: &mut Entry, reason: &'static str, now_ms: i64) -> ApprovalChange {
    entry.state = ApprovalState::Cancelled;
    entry.decision = Some("cancelled");
    entry.cancel_reason = Some(reason);
    entry.decided_at_ms = Some(now_ms);
    entry.cancel_pending = false;
    let wake = entry.wake.clone();
    let _ = wake.send_modify(|value| *value = value.wrapping_add(1));
    change_of(entry, now_ms)
}

fn change_of(entry: &Entry, decided_at_ms: i64) -> ApprovalChange {
    ApprovalChange {
        facts: entry.facts.clone(),
        state: entry.state,
        decision: entry.decision.unwrap_or("cancelled"),
        reason: entry.cancel_reason,
        decided_at_ms,
    }
}

fn binding_hash(
    salt: &[u8; 32],
    device_id: &str,
    spec: &ApprovalSpec<'_>,
    created_at_ms: i64,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(salt);
    hasher.update([0u8]);
    hasher.update(device_id.as_bytes());
    hasher.update([0u8]);
    hasher.update(spec.tool.as_bytes());
    hasher.update([0u8]);
    let args = serde_json::to_vec(spec.args).unwrap_or_default();
    hasher.update(args);
    hasher.update([0u8]);
    hasher.update(spec.subject.holder_kind.as_bytes());
    hasher.update(b":");
    hasher.update(spec.subject.holder_id.as_bytes());
    hasher.update([0u8]);
    hasher.update(spec.task_id.unwrap_or("").as_bytes());
    hasher.update([0u8]);
    hasher.update(spec.session_id.unwrap_or("").as_bytes());
    hasher.update([0u8]);
    hasher.update(spec.call.as_bytes());
    hasher.update([0u8]);
    hasher.update(created_at_ms.to_le_bytes());
    let digest = hasher.finalize();
    hex(&digest)[..16].to_owned()
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operator::policy::PolicyScope;

    fn spec<'a>(
        args: &'a Map<String, Value>,
        call: &'a str,
        holder: &'a str,
        task: Option<&'a str>,
        expires_at_ms: i64,
    ) -> ApprovalSpec<'a> {
        ApprovalSpec {
            tool: "runs.exec",
            args,
            args_summary: Some("command=git status"),
            call,
            task_id: task,
            session_id: None,
            session_kind: None,
            subject: ApprovalSubject {
                holder_kind: "install",
                holder_id: holder,
                credential_kind: "install_token",
                credential_id: "install",
                caller_device_id: None,
            },
            client_name: Some("DeepSeek Harness"),
            client_version: Some("0.4.0"),
            expires_at_ms,
        }
    }

    fn args(command: &str) -> Map<String, Value> {
        let mut map = Map::new();
        map.insert("command".to_owned(), json!(command));
        map
    }

    #[test]
    fn ttl_is_min_of_sixty_seconds_and_the_call_deadline_minus_margin() {
        // No call deadline: the 60 s cap.
        assert_eq!(ttl_expires_at(1_000, None), Some(61_000));
        // A long deadline: still capped at 60 s.
        assert_eq!(ttl_expires_at(1_000, Some(1_000_000)), Some(61_000));
        // A shorter deadline: deadline - 250 ms.
        assert_eq!(ttl_expires_at(1_000, Some(10_000)), Some(9_750));
        // Under 500 ms remaining: no pending at all.
        assert_eq!(ttl_expires_at(1_000, Some(1_400)), None);
        assert_eq!(ttl_expires_at(1_000, Some(1_499)), None);
        // Exactly 500 ms remaining is allowed.
        assert_eq!(ttl_expires_at(1_000, Some(1_750)), Some(1_500));
        // A deadline already in the past is never a pending.
        assert_eq!(ttl_expires_at(1_000, Some(900)), None);
    }

    #[test]
    fn a_pending_approval_carries_exact_args_a_salted_binding_and_single_use_transitions() {
        let registry = ApprovalRegistry::new("device-a".to_owned());
        let args_one = args("git status");
        let handle = registry
            .request(
                &spec(&args_one, "call-1", "install", Some("task-a"), 61_000),
                1_000,
            )
            .expect("pending");
        assert_eq!(registry.pending_count(), 1);
        assert!(handle.approval_id.starts_with("apr_"));
        assert_eq!(handle.approval_id.len(), 36, "apr_ + 32 hex characters");

        let pending = registry.list(Some("task-a"));
        assert_eq!(pending["pending"].as_array().unwrap().len(), 1);
        let entry = &pending["pending"][0];
        assert_eq!(entry["state"], "pending");
        assert_eq!(entry["tool"], "runs.exec");
        assert_eq!(entry["args_summary"], "command=git status");
        assert_eq!(entry["holder"]["kind"], "install");
        assert_eq!(entry["credential"]["kind"], "install_token");
        assert_eq!(entry["client"]["name"], "DeepSeek Harness");
        assert_eq!(entry["call"], "call-1");
        assert_eq!(entry["binding"].as_str().unwrap().len(), 16);
        assert_eq!(entry["created_at_ms"], 1_000);
        assert_eq!(entry["expires_at_ms"], 61_000);
        assert!(
            entry.get("args").is_none(),
            "the exact arguments are stored server-side, never listed"
        );
        assert_eq!(
            registry.list(Some("task-b"))["pending"]
                .as_array()
                .unwrap()
                .len(),
            0
        );

        // Claim then finish an allow_once: the state becomes allowed_once and the entry leaves
        // the pending list exactly once.
        let claimed = registry
            .claim_decision(&handle.approval_id, Decision::AllowOnce, 2_000)
            .expect("claim");
        assert_eq!(claimed.decision, Decision::AllowOnce);
        assert_eq!(claimed.facts.created_at_ms, 1_000);
        let change = registry.finish_decision(&claimed, 2_000).expect("finish");
        assert_eq!(change.state, ApprovalState::AllowedOnce);
        assert_eq!(change.decision, "allow_once");
        assert_eq!(registry.pending_count(), 0);
        // A second decision is refused: never reusable.
        let second = registry
            .claim_decision(&handle.approval_id, Decision::AllowOnce, 2_100)
            .unwrap_err();
        assert_eq!((second.http, second.code), (409, "approval_not_pending"));
        assert_eq!(second.state, Some(ApprovalState::AllowedOnce));
        // The recent ring lists the decision, the pending list is empty.
        let list = registry.list(None);
        assert_eq!(list["pending"].as_array().unwrap().len(), 0);
        assert_eq!(list["recent"][0]["state"], "allowed_once");
        assert_eq!(list["recent"][0]["decision"], "allow_once");
        assert_eq!(list["recent"][0]["decided_at_ms"], 2_000);
    }

    #[test]
    fn the_binding_changes_with_any_bound_field_and_the_salt() {
        let one = args("git status");
        let two = args("rm -rf /");
        let registry_a = ApprovalRegistry::new("device-a".to_owned());
        let registry_b = ApprovalRegistry::new("device-a".to_owned());
        let other_device = ApprovalRegistry::new("device-b".to_owned());
        let binding = |registry: &ApprovalRegistry,
                       args: &Map<String, Value>,
                       call: &str,
                       task: Option<&str>,
                       created: i64|
         -> String {
            let s = spec(args, call, "install", task, 61_000);
            binding_hash(&registry.salt, &registry.device_id, &s, created)
        };
        let base = binding(&registry_a, &one, "call-1", Some("task-a"), 1_000);
        assert_eq!(base.len(), 16);
        assert_eq!(
            base,
            binding(&registry_a, &one, "call-1", Some("task-a"), 1_000),
            "the same binding inputs are deterministic"
        );
        assert_ne!(
            base,
            binding(&registry_a, &two, "call-1", Some("task-a"), 1_000),
            "args"
        );
        assert_ne!(
            base,
            binding(&registry_a, &one, "call-2", Some("task-a"), 1_000),
            "call"
        );
        assert_ne!(
            base,
            binding(&registry_a, &one, "call-1", Some("task-b"), 1_000),
            "task"
        );
        assert_ne!(
            base,
            binding(&registry_a, &one, "call-1", Some("task-a"), 1_001),
            "created"
        );
        assert_ne!(
            base,
            binding(&registry_b, &one, "call-1", Some("task-a"), 1_000),
            "salt"
        );
        assert_ne!(
            base,
            binding(&other_device, &one, "call-1", Some("task-a"), 1_000),
            "device id"
        );
    }

    #[test]
    fn caps_refuse_the_33rd_pending_the_5th_per_holder_and_the_5th_per_task() {
        // Per-holder cap: 4 pending for one holder, the 5th is refused, another holder is fine.
        let registry = ApprovalRegistry::new("device-a".to_owned());
        let a = args("one");
        for index in 0..MAX_PENDING_PER_HOLDER {
            registry
                .request(
                    &spec(&a, &format!("call-{index}"), "holder-a", None, 61_000),
                    1_000 + index as i64,
                )
                .expect("within the holder cap");
        }
        let refused = registry
            .request(&spec(&a, "call-x", "holder-a", None, 61_000), 2_000)
            .unwrap_err();
        assert_eq!(refused, RequestError::HolderLimit);
        assert!(registry
            .request(&spec(&a, "call-y", "holder-b", None, 61_000), 2_000)
            .is_ok());

        // Per-task cap: 4 pending on one task, the 5th on that task is refused.
        let registry = ApprovalRegistry::new("device-a".to_owned());
        for index in 0..MAX_PENDING_PER_TASK {
            registry
                .request(
                    &spec(
                        &a,
                        &format!("task-call-{index}"),
                        &format!("h{index}"),
                        Some("task-1"),
                        61_000,
                    ),
                    1_000 + index as i64,
                )
                .expect("within the task cap");
        }
        let refused = registry
            .request(
                &spec(&a, "task-call-x", "h-x", Some("task-1"), 61_000),
                2_000,
            )
            .unwrap_err();
        assert_eq!(refused, RequestError::TaskLimit);

        // Process-wide cap: 32 pending, the 33rd is refused.
        let registry = ApprovalRegistry::new("device-a".to_owned());
        for index in 0..MAX_PENDING {
            registry
                .request(
                    &spec(
                        &a,
                        &format!("global-{index}"),
                        &format!("holder-{index}"),
                        None,
                        61_000,
                    ),
                    1_000 + index as i64,
                )
                .expect("within the global cap");
        }
        let refused = registry
            .request(&spec(&a, "global-x", "holder-x", None, 61_000), 2_000)
            .unwrap_err();
        assert_eq!(refused, RequestError::QueueFull);
    }

    #[test]
    fn ttl_expiry_deny_and_cancel_are_single_winner_transitions() {
        let args_one = args("git status");
        // TTL expiry: once expired the decision is refused 409 approval_expired; no double rows.
        let registry = ApprovalRegistry::new("device-a".to_owned());
        let handle = registry
            .request(&spec(&args_one, "call-1", "install", None, 1_500), 1_000)
            .expect("pending");
        assert!(registry.expire(&handle.approval_id, 1_499).is_none());
        let expired = registry
            .expire(&handle.approval_id, 1_500)
            .expect("expired row");
        assert_eq!(expired.state, ApprovalState::Expired);
        assert_eq!(expired.decision, "expired");
        assert!(registry.expire(&handle.approval_id, 1_600).is_none());
        assert_eq!(
            registry.state(&handle.approval_id).unwrap().state,
            ApprovalState::Expired
        );
        let refused = registry
            .claim_decision(&handle.approval_id, Decision::AllowOnce, 1_600)
            .unwrap_err();
        assert_eq!((refused.http, refused.code), (409, "approval_expired"));
        assert_eq!(refused.state, Some(ApprovalState::Expired));

        // A decision that arrives at/after the deadline expires the entry itself and answers 409.
        let handle = registry
            .request(&spec(&args_one, "call-2", "install", None, 2_500), 2_000)
            .expect("pending");
        let late = registry
            .claim_decision(&handle.approval_id, Decision::AllowOnce, 2_500)
            .unwrap_err();
        assert_eq!((late.http, late.code), (409, "approval_expired"));
        let transition = late
            .transition
            .expect("the claim's expiry transition is audited");
        assert_eq!(transition.state, ApprovalState::Expired);
        assert_eq!(registry.pending_count(), 0);

        // Deny: decision commits, waiter reads denied.
        let handle = registry
            .request(&spec(&args_one, "call-3", "install", None, 61_000), 3_000)
            .expect("pending");
        let claimed = registry
            .claim_decision(&handle.approval_id, Decision::Deny, 3_100)
            .expect("claim deny");
        registry.finish_decision(&claimed, 3_100).unwrap();
        assert_eq!(
            registry.state(&handle.approval_id).unwrap().state,
            ApprovalState::Denied
        );

        // Cancellation: pending -> cancelled with reason; late decisions are 409 approval_cancelled.
        let handle = registry
            .request(&spec(&args_one, "call-4", "install", None, 61_000), 4_000)
            .expect("pending");
        let cancelled = registry.cancel_trace("call-4", REASON_PAGE_CLOSED, 4_100);
        assert_eq!(cancelled.len(), 1);
        assert_eq!(cancelled[0].state, ApprovalState::Cancelled);
        assert_eq!(cancelled[0].decision, "cancelled");
        assert_eq!(cancelled[0].reason, Some(REASON_PAGE_CLOSED));
        assert!(
            registry
                .cancel_trace("call-4", REASON_PAGE_CLOSED, 4_200)
                .is_empty(),
            "once only"
        );
        let late = registry
            .claim_decision(&handle.approval_id, Decision::AllowOnce, 4_200)
            .unwrap_err();
        assert_eq!((late.http, late.code), (409, "approval_cancelled"));
    }

    #[tokio::test]
    async fn a_cancel_that_arrives_while_a_decision_is_being_audited_marks_the_waiter() {
        let args_one = args("git status");
        let registry = ApprovalRegistry::new("device-a".to_owned());
        let mut handle = registry
            .request(
                &spec(&args_one, "call-race", "install", None, 61_000),
                1_000,
            )
            .expect("pending");
        let claimed = registry
            .claim_decision(&handle.approval_id, Decision::AllowOnce, 1_100)
            .expect("claim allow");
        // Cancellation arrives between claim and finish (e.g. caller disconnected while the
        // operator's decision audit row was being written): it does not overwrite the state, but
        // marks the waiter so the call must not invoke even if the decision commits.
        let cancelled = registry.cancel_task("no-task", REASON_CALLER_DISCONNECTED, 1_150);
        assert!(cancelled.is_empty());
        let cancelled = registry.cancel_trace("call-race", REASON_CALLER_DISCONNECTED, 1_150);
        assert!(cancelled.is_empty());
        let view = registry.state(&handle.approval_id).unwrap();
        assert_eq!(view.state, ApprovalState::Pending);
        assert!(view.cancel_pending);
        // Wake must happen when the decision commits; the waiter sees AllowedOnce + cancel_pending.
        let finish = registry.finish_decision(&claimed, 1_200).unwrap();
        assert_eq!(finish.state, ApprovalState::AllowedOnce);
        let changed =
            tokio::time::timeout(std::time::Duration::from_millis(200), handle.changed()).await;
        assert!(changed.is_ok(), "finish wakes the waiter");
        let view = registry.state(&handle.approval_id).unwrap();
        assert_eq!(view.state, ApprovalState::AllowedOnce);
        assert!(
            view.cancel_pending,
            "the waiter refuses instead of invoking"
        );
    }

    #[test]
    fn the_decision_rate_limit_refuses_after_ten_decisions_in_one_second() {
        let args_one = args("git status");
        let registry = ApprovalRegistry::new("device-a".to_owned());
        for index in 0..DECISIONS_PER_SECOND {
            let handle = registry
                .request(
                    &spec(&args_one, &format!("rate-{index}"), "install", None, 61_000),
                    1_000,
                )
                .expect("pending");
            let claimed = registry
                .claim_decision(&handle.approval_id, Decision::Deny, 1_000)
                .expect("within the decision rate");
            registry.finish_decision(&claimed, 1_000).unwrap();
        }
        let handle = registry
            .request(&spec(&args_one, "rate-x", "install", None, 61_000), 1_500)
            .expect("pending");
        let refused = registry
            .claim_decision(&handle.approval_id, Decision::AllowOnce, 1_500)
            .unwrap_err();
        assert_eq!((refused.http, refused.code), (429, "rate_limited"));
        assert!(refused.retry_after_ms.is_some());
        // After the window slides past one second the same decision is accepted.
        let claimed = registry
            .claim_decision(&handle.approval_id, Decision::AllowOnce, 2_100)
            .expect("window slid");
        assert_eq!(claimed.decision, Decision::AllowOnce);
    }

    #[test]
    fn audit_and_event_rows_are_closed_and_carry_no_argument_values() {
        let registry = ApprovalRegistry::new("device-a".to_owned());
        let sensitive = args("echo SENTINEL_SECRET_VALUE");
        let handle = registry
            .request(
                &ApprovalSpec {
                    args_summary: Some("command=echo [redacted]"),
                    ..spec(&sensitive, "call-1", "install", Some("task-a"), 61_000)
                },
                1_000,
            )
            .expect("pending");
        let pending = registry.list(None)["pending"][0].clone();
        let requested_row = registry.state(&handle.approval_id).expect("state");
        assert_eq!(requested_row.state, ApprovalState::Pending);
        // The pending object the page reads carries the scrubbed summary and never the argument
        // (the exact arguments stay inside the registry for the replay).
        let text = pending.to_string();
        assert!(!text.contains("SENTINEL_SECRET_VALUE"), "{text}");
        assert!(text.contains("command=echo [redacted]"));
        // The audit/event row repeats only closed facts and carries no txn field.
        let claimed = registry
            .claim_decision(&handle.approval_id, Decision::Deny, 1_100)
            .expect("claim");
        let change = registry.finish_decision(&claimed, 1_100).expect("finish");
        let audit = change.decided_row().audit_json(1_100);
        let serialized = audit.to_string();
        assert!(
            serialized.contains("\"event\":\"approval.decided\""),
            "{serialized}"
        );
        assert!(serialized.contains("\"decision\":\"deny\""));
        assert!(serialized.contains("\"state\":\"denied\""));
        assert!(!serialized.contains("SENTINEL_SECRET_VALUE"));
        assert!(audit.get("txn").is_none(), "approval rows never carry txn");
        let again = registry
            .claim_decision(&handle.approval_id, Decision::AllowOnce, 1_200)
            .unwrap_err();
        assert_eq!(again.code, "approval_not_pending");
        let _ = PolicyScope::default();
    }
}

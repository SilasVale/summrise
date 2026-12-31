//! The task record: one AI work episode, its one working transaction, and its bound sessions.
//!
//! The live records live in [`super::TxnRegistry`] behind the same lock as the transactions, so a
//! task's creation, its working transaction, its counters and its ending are atomic. This module
//! owns the value shapes and their JSON projections; `task_ops.rs` owns the operations.
//!
//! A task is display data plus ownership: nothing here authorizes beyond holder equality and the
//! closed state machine. `paused` and `ai_detached` are flags on a `running` task (D5/D9), never
//! states of their own.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use summrise_core::task::{
    ClientAttribution, Plan, TaskOrigin, TaskState, TaskTextError, MAX_OPEN_TASKS_PER_HOLDER,
    MAX_TASK_SESSIONS, TASK_IDLE_MAX_MS, TASK_IDLE_MIN_MS, TASK_IDLE_TIMEOUT_MS,
    TASK_LIST_DEFAULT_LIMIT, TASK_LIST_MAX_LIMIT,
};
use summrise_core::{Holder, TaskId, TxnId, MAX_OPEN_TXNS};

/// The reason `task.expired` carries when capacity pressure evicted a resting task.
pub(crate) const TASK_CAPACITY_REASON: &str = "capacity";
/// How often the background reaper sweeps idle transactions and tasks: five minutes, matching
/// the legacy transaction sweep and the design's "reaper tick stays 5 min". Idle expiry happens
/// on the task's own bound plus at most one tick; paused and handed-over tasks never expire.
pub(crate) const TASK_REAP_INTERVAL_MS: u64 = 5 * 60 * 1000;

/// The reason sentence one task's idle expiry carries: names the actual bound that elapsed
/// (`idle_timeout_ms`), so a 5-minute task never reports 30 minutes. Whole minutes read as
/// "N minutes"; a non-whole-minute bound (only reachable in tests) reads as milliseconds.
pub(crate) fn idle_expiry_reason(idle_timeout_ms: i64) -> String {
    if idle_timeout_ms > 0 && idle_timeout_ms % 60_000 == 0 {
        let minutes = idle_timeout_ms / 60_000;
        let unit = if minutes == 1 { "minute" } else { "minutes" };
        format!("the task was idle for {minutes} {unit}")
    } else {
        format!("the task was idle for {idle_timeout_ms} milliseconds")
    }
}

/// One session or live object a task owns: a terminal session today, browser targets and runs
/// when their registries carry attribution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TaskSession {
    /// The object's own id (a terminal session id, browser target id or run id).
    pub(crate) id: String,
    /// `terminal`, `browser` or `run`.
    pub(crate) kind: &'static str,
    /// The tool that created it (`terminal.create`, `browser.open`, `runs.exec`).
    pub(crate) tool: String,
    /// The holder that created it.
    pub(crate) holder: Holder,
    /// When it was attached, on the device clock.
    pub(crate) started_at_ms: i64,
    /// `open` or `closed`.
    pub(crate) state: &'static str,
}

impl TaskSession {
    /// The read projection the task status and the page use.
    pub(crate) fn json(&self) -> Value {
        let mut row = json!({
            "id": self.id,
            "kind": self.kind,
            "tool": self.tool,
            "state": self.state,
            "started_at_ms": self.started_at_ms,
            "holder": self.holder.identity(),
        });
        // The target a browser page or run session names, derived from the task-session id
        // (`browser:<target>`, `run:<run id>`): the page's observation filter and a reader that
        // only has `task.status` can name the page target / run id without parsing the id.
        if let Some(target) = self
            .id
            .strip_prefix("browser:")
            .or_else(|| self.id.strip_prefix("run:"))
        {
            row["target"] = json!(target);
        }
        row
    }
}

/// One task: the holder's declared unit of work and everything the device observed under it.
#[derive(Clone, Debug)]
pub(crate) struct Task {
    /// The public id: `task-<device16>-<boot>-<seq>`.
    pub(crate) id: TaskId,
    /// One-line title, 1..=200 characters (untrusted display text).
    pub(crate) title: String,
    /// Optional plan, 1..=12 steps.
    pub(crate) plan: Option<Plan>,
    /// The closed state.
    pub(crate) state: TaskState,
    /// Whether an operator paused the task (D5: a flag on `running`; pause lane writes it).
    pub(crate) paused: bool,
    /// When the pause was set.
    pub(crate) paused_at_ms: Option<i64>,
    /// How the task came to exist.
    pub(crate) origin: TaskOrigin,
    /// The holder that began (or was given) the task.
    pub(crate) by: Holder,
    /// The holder the task was handed to by an operator (handover lane writes it).
    pub(crate) handed_to: Option<Holder>,
    /// When the handover happened.
    pub(crate) handed_over_at_ms: Option<i64>,
    /// The AI client attribution, when the door captured one.
    pub(crate) client: Option<ClientAttribution>,
    /// The one working transaction that carries the task's calls and counters.
    pub(crate) txn: TxnId,
    /// When the task began.
    pub(crate) started_at_ms: i64,
    /// When it ended, if it has.
    pub(crate) ended_at_ms: Option<i64>,
    /// The holder that ended it, when a holder did (expiry and capacity leave this `None`).
    pub(crate) ended_by: Option<Holder>,
    /// The abort reason or end reason (`<= 200` characters).
    pub(crate) reason: Option<String>,
    /// The plan index the latest step-carrying call named, `None` when no plan.
    pub(crate) current_step: Option<usize>,
    /// Last activity on the device clock: task-bound call, task.begin/update/status, attach.
    pub(crate) last_activity_ms: i64,
    /// The idle bound this task was begun with (30 minutes unless `task.begin` asked otherwise).
    pub(crate) idle_timeout_ms: i64,
    /// Whether the AI connection that owned the task was observed leaving (resumable, D9/D10).
    pub(crate) ai_detached: bool,
    /// When the detach was observed.
    pub(crate) detached_at_ms: Option<i64>,
    /// Calls currently in flight under the task (in-memory only; capacity eviction skips them).
    pub(crate) in_flight: u32,
    /// Admitted calls under the task (including exempt reads); the receipt's `calls`.
    pub(crate) calls: u64,
    /// Admitted calls whose dispatch failed.
    pub(crate) failures: u64,
    /// Calls denied before dispatch with the task resolved.
    pub(crate) refusals: u64,
    /// Approval requests raised for the task (the approval lane increments this).
    pub(crate) approvals: u64,
    /// Sessions and live objects the task owns, by id.
    pub(crate) sessions: BTreeMap<String, TaskSession>,
}

impl Task {
    /// The holder that may read, change, end or ride the task right now.
    pub(crate) fn effective_holder(&self) -> &Holder {
        self.handed_to.as_ref().unwrap_or(&self.by)
    }

    /// Whether the task is open (`running`, paused included).
    pub(crate) fn is_running(&self) -> bool {
        self.state == TaskState::Running
    }

    /// When the idle bound would expire this task (last activity + its idle timeout).
    pub(crate) fn idle_expires_at_ms(&self) -> i64 {
        self.last_activity_ms.saturating_add(self.idle_timeout_ms)
    }

    /// The plan as the public array, or `null` when none was declared.
    pub(crate) fn plan_json(&self) -> Value {
        match &self.plan {
            Some(plan) => serde_json::to_value(plan).unwrap_or(Value::Null),
            None => Value::Null,
        }
    }

    /// The number of declared plan steps (0 when no plan).
    pub(crate) fn plan_steps(&self) -> usize {
        self.plan.as_ref().map(Vec::len).unwrap_or(0)
    }

    /// `task.begin`'s answer: the work badge the model reads. The original
    /// `{task_id, state, started_at_ms, plan}` shape stays; the additive fields name the title,
    /// origin, client attribution, idle bound and the next steps (continue under this current
    /// task, and end it with an outcome).
    pub(crate) fn begin_json(&self) -> Value {
        let mut badge = json!({
            "task_id": self.id.as_str(),
            "title": self.title,
            "state": self.state.as_str(),
            "started_at_ms": self.started_at_ms,
            "plan": self.plan_json(),
            "origin": self.origin.as_str(),
            "idle_timeout_ms": self.idle_timeout_ms,
            "idle_expires_at_ms": self.idle_expires_at_ms(),
            "next": {
                "hint": "Calls you make now run under this task; no task_id is needed per call. Read any related_records with records.get before starting; when done, automatically save any repeatable procedure with records.save or task.end's record, then call task.end. task.list or task.status recovers a task after reconnect.",
                "end": {
                    "tool": "task.end",
                    "arguments": {
                        "task_id": self.id.as_str(),
                        "outcome": "completed",
                    },
                },
            },
        });
        if let Some(client) = &self.client {
            badge["client"] = serde_json::to_value(client).unwrap_or(Value::Null);
        }
        badge
    }

    /// `task.update`'s answer: the changed title/plan and the current step.
    pub(crate) fn update_json(&self) -> Value {
        json!({
            "task_id": self.id.as_str(),
            "state": self.state.as_str(),
            "title": self.title,
            "plan": self.plan_json(),
            "current_step": self.current_step,
        })
    }

    /// `task.end`'s receipt: the declaration beside what the device observed.
    pub(crate) fn receipt_json(&self) -> Value {
        let mut receipt = json!({
            "task_id": self.id.as_str(),
            "state": self.state.as_str(),
            "started_at_ms": self.started_at_ms,
            "ended_at_ms": self.ended_at_ms,
            "calls": self.calls,
            "failures": self.failures,
            "refusals": self.refusals,
            "approvals": self.approvals,
            "sessions": self.sessions.len(),
            "duration_ms": self.duration_ms(),
        });
        if let Some(reason) = &self.reason {
            receipt["reason"] = json!(reason);
        }
        receipt
    }

    /// `task.status`'s answer: live state, plan, current step, sessions and counters.
    pub(crate) fn status_json(&self) -> Value {
        let sessions: Vec<Value> = self.sessions.values().map(TaskSession::json).collect();
        let mut status = json!({
            "task_id": self.id.as_str(),
            "state": self.state.as_str(),
            "title": self.title,
            "plan": self.plan_json(),
            "current_step": self.current_step,
            "sessions": sessions,
            "session_limit": MAX_TASK_SESSIONS,
            "calls": self.calls,
            "failures": self.failures,
            "refusals": self.refusals,
            "approvals": self.approvals,
            "started_at_ms": self.started_at_ms,
            "paused": self.paused,
            "origin": self.origin.as_str(),
            "ai_detached": self.ai_detached,
            "last_activity_ms": self.last_activity_ms,
        });
        if self.is_running() {
            status["idle_timeout_ms"] = json!(self.idle_timeout_ms);
            status["idle_expires_at_ms"] = json!(self.idle_expires_at_ms());
        }
        if let Some(ended) = self.ended_at_ms {
            status["ended_at_ms"] = json!(ended);
            status["duration_ms"] = json!(self.duration_ms());
        }
        if let Some(client) = &self.client {
            status["client"] = serde_json::to_value(client).unwrap_or(Value::Null);
        }
        if let Some(paused_at_ms) = self.paused_at_ms {
            status["paused_at_ms"] = json!(paused_at_ms);
        }
        if let Some(detached_at_ms) = self.detached_at_ms {
            status["detached_at_ms"] = json!(detached_at_ms);
        }
        if let Some(handed_over_at_ms) = self.handed_over_at_ms {
            status["handed_over_at_ms"] = json!(handed_over_at_ms);
        }
        if let Some(reason) = &self.reason {
            status["reason"] = json!(reason);
        }
        status
    }

    /// The bounded summary `task.list` and the page's task list return, newest first.
    pub(crate) fn summary_json(&self) -> Value {
        let mut summary = json!({
            "task_id": self.id.as_str(),
            "title": self.title,
            "state": self.state.as_str(),
            "origin": self.origin.as_str(),
            "paused": self.paused,
            "ai_detached": self.ai_detached,
            "plan_steps": self.plan_steps(),
            "current_step": self.current_step,
            "started_at_ms": self.started_at_ms,
            "last_activity_ms": self.last_activity_ms,
            "sessions": self.sessions.len(),
            "session_limit": MAX_TASK_SESSIONS,
        });
        if self.is_running() {
            summary["idle_expires_at_ms"] = json!(self.idle_expires_at_ms());
        }
        if let Some(ended) = self.ended_at_ms {
            summary["ended_at_ms"] = json!(ended);
            summary["duration_ms"] = json!(self.duration_ms());
        }
        if let Some(client) = &self.client {
            summary["client"] = serde_json::to_value(client).unwrap_or(Value::Null);
        }
        if let Some(detached_at_ms) = self.detached_at_ms {
            summary["detached_at_ms"] = json!(detached_at_ms);
        }
        summary
    }

    /// The local page's task summary: [`Task::summary_json`] plus the bounded call-derived facts
    /// the page's multi-task view needs — `failures` (the task's existing counter), `last_tool`
    /// (the newest call card's tool, `null` when there is none) and `active_call` (the in-flight
    /// call's `tool`, `title` and `started_at_ms`, `null` when no call is in flight). The MCP
    /// `task.list` summary stays [`Task::summary_json`], so these fields are local-page only; they
    /// are derived from the recent-call card ring by the caller, never persisted.
    ///
    /// `active_call` is `Some((tool, title, started_at_ms))` for the in-flight call.
    pub(crate) fn local_summary_json(
        &self,
        last_tool: Option<&str>,
        active_call: Option<(&str, &str, i64)>,
    ) -> Value {
        let mut summary = self.summary_json();
        summary["failures"] = json!(self.failures);
        summary["last_tool"] = json!(last_tool);
        summary["active_call"] = match active_call {
            Some((tool, title, started_at_ms)) => json!({
                "tool": tool,
                "title": title,
                "started_at_ms": started_at_ms,
            }),
            None => Value::Null,
        };
        summary
    }

    /// How long the task ran (or has run so far), in milliseconds.
    pub(crate) fn duration_ms(&self) -> u64 {
        let end = self.ended_at_ms.unwrap_or(self.last_activity_ms);
        end.saturating_sub(self.started_at_ms).max(0) as u64
    }

    /// The journal payload shared by `task.started` / `task.updated` / `task.detached` /
    /// `task.attached`: the identity and live clocks every task event carries.
    pub(crate) fn event_facts(&self, call: Option<&str>) -> Value {
        let mut facts = json!({
            "task_id": self.id.as_str(),
            "title": self.title,
            "state": self.state.as_str(),
            "origin": self.origin.as_str(),
            "paused": self.paused,
            "ai_detached": self.ai_detached,
            "plan": self.plan_json(),
            "current_step": self.current_step,
            "session_limit": MAX_TASK_SESSIONS,
            "started_at_ms": self.started_at_ms,
            "last_activity_ms": self.last_activity_ms,
            "holder_kind": self.effective_holder().kind.as_str(),
            "holder_id": self.effective_holder().identity(),
        });
        if self.is_running() {
            facts["idle_timeout_ms"] = json!(self.idle_timeout_ms);
            facts["idle_expires_at_ms"] = json!(self.idle_expires_at_ms());
        }
        if let Some(call) = call {
            facts["call"] = json!(call);
        }
        if let Some(client) = &self.client {
            facts["client_name"] = json!(client.name);
            if let Some(version) = &client.version {
                facts["client_version"] = json!(version);
            }
        }
        facts
    }

    /// The journal payload `task.ended` and `task.expired` share: the receipt plus attribution.
    pub(crate) fn ended_event(&self, reason: Option<&str>, call: Option<&str>) -> Value {
        let mut facts = json!({
            "task_id": self.id.as_str(),
            "title": self.title,
            "state": self.state.as_str(),
            "outcome": self.state.as_str(),
            "origin": self.origin.as_str(),
            "started_at_ms": self.started_at_ms,
            "ended_at_ms": self.ended_at_ms,
            "last_activity_ms": self.last_activity_ms,
            "calls": self.calls,
            "failures": self.failures,
            "refusals": self.refusals,
            "approvals": self.approvals,
            "sessions": self.sessions.len(),
            "session_limit": MAX_TASK_SESSIONS,
            "duration_ms": self.duration_ms(),
            "holder_kind": self.effective_holder().kind.as_str(),
            "holder_id": self.effective_holder().identity(),
        });
        if let Some(reason) = reason {
            facts["reason"] = json!(reason);
        }
        if let Some(ended_by) = &self.ended_by {
            facts["ended_by_kind"] = json!(ended_by.kind.as_str());
            facts["ended_by_id"] = json!(ended_by.identity());
        }
        if let Some(call) = call {
            facts["call"] = json!(call);
        }
        if let Some(client) = &self.client {
            facts["client_name"] = json!(client.name);
            if let Some(version) = &client.version {
                facts["client_version"] = json!(version);
            }
        }
        facts
    }
}

/// Why a task operation was refused. Each carries a closed code and its bounded data facts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TaskError {
    /// The title, plan or key was not acceptable text; mapped to an argument refusal (`-32602`).
    Text(TaskTextError),
    /// No task with that id is live or retained.
    Unknown,
    /// The task already ended (state is completed, aborted or expired).
    Ended {
        /// The terminal state it is in.
        state: TaskState,
    },
    /// The caller is not the task's effective holder.
    NotOwned,
    /// The task was handed over to the local operator and the caller is its former owner.
    HandedOver,
    /// The task is paused by the local operator; the AI holder may not change or end it until
    /// the operator resumes it (an operator/page call is not blocked by pause).
    Paused {
        /// The state that blocks the call (`running` while paused).
        state: TaskState,
        /// Whether retrying later may work (a pause retries; handover never retries for the
        /// former owner).
        retryable: bool,
    },
    /// A `task.begin` key was reused with different title or plan.
    KeyConflict,
    /// The open-task or per-holder cap is reached and no resting task could be evicted.
    TooMany {
        /// The device-wide working-transaction cap.
        max_open: usize,
        /// The per-holder working-task cap.
        per_holder: usize,
    },
    /// A task cannot attribute more sessions.
    TooManySessions {
        /// The per-task cap.
        max: usize,
    },
}

impl TaskError {
    /// The closed code the audit row, the tool refusal and `call.denied` all carry.
    pub(crate) fn code(&self) -> &'static str {
        match self {
            TaskError::Text(error) => error.code(),
            TaskError::Unknown => "task_unknown",
            TaskError::Ended { .. } => "task_ended",
            TaskError::NotOwned => "task_not_owned",
            TaskError::HandedOver => "task_handed_over",
            TaskError::Paused { .. } => "task_paused",
            TaskError::KeyConflict => "task_key_conflict",
            TaskError::TooMany { .. } => "too_many_tasks",
            TaskError::TooManySessions { .. } => "too_many_sessions",
        }
    }

    /// The structured data a tool refusal carries in `structuredContent`.
    pub(crate) fn data(&self) -> Value {
        match self {
            TaskError::Text(error) => json!({ "code": error.code() }),
            TaskError::Unknown => json!({ "code": "task_unknown" }),
            TaskError::Ended { state } => json!({ "code": "task_ended", "state": state.as_str() }),
            TaskError::NotOwned => json!({ "code": "task_not_owned" }),
            TaskError::HandedOver => json!({
                "code": "task_handed_over",
                "state": "handed_over",
            }),
            TaskError::Paused { state, retryable } => {
                let mut data = json!({
                    "code": "task_paused",
                    "state": state.as_str(),
                    "retryable": retryable,
                });
                if *retryable {
                    data["retry_after_ms"] = json!(1000);
                }
                data
            }
            TaskError::KeyConflict => json!({ "code": "task_key_conflict" }),
            TaskError::TooMany {
                max_open,
                per_holder,
            } => json!({
                "code": "too_many_tasks",
                "max_open": max_open,
                "per_holder": per_holder,
            }),
            TaskError::TooManySessions { max } => {
                json!({ "code": "too_many_sessions", "max": max })
            }
        }
    }

    /// The one-line refusal sentence naming the code and the next action.
    pub(crate) fn message(&self, tool: &str) -> String {
        let code = self.code();
        let detail = match self {
            TaskError::Text(error) => return format!("{tool}: {code}: {error}"),
            TaskError::Unknown => {
                "no task with that id exists on this device; if the machine restarted, its live \
                 tasks were reset — begin a new task with `task.begin`"
            }
            TaskError::Ended { state } => {
                return format!(
                    "{tool}: {code}: that task already ended ({}); begin a new one with \
                     `task.begin`",
                    state.as_str()
                )
            }
            TaskError::NotOwned => {
                "that task belongs to another holder; only the holder that began it may read or \
                 change it"
            }
            TaskError::HandedOver => {
                "that task was handed over to the local operator; only the operator may act on it"
            }
            TaskError::Paused { .. } => {
                "that task is paused by the local operator; wait for the operator to resume it, \
                 or end it from the local page"
            }
            TaskError::KeyConflict => {
                "that idempotency key was already used for a task with a different title or plan; \
                 use the original title and plan, or a new key"
            }
            TaskError::TooMany { .. } => {
                "too many working tasks are open on this device and none is idle enough to evict; \
                 end one with `task.end` or wait for idle expiry, then begin again"
            }
            TaskError::TooManySessions { max } => {
                return format!(
                    "{tool}: {code}: this task already holds its {max}-session attribution \
                     limit; end it and begin a new one"
                );
            }
        };
        format!("{tool}: {code}: {detail}")
    }
}

/// What one `begin_task` produced: a freshly minted task, or the one an idempotency key named,
/// plus any resting tasks capacity pressure evicted (`task.expired` reason `capacity`).
#[derive(Clone, Debug)]
pub(crate) struct TaskBegin {
    /// The task record.
    pub(crate) task: Task,
    /// `true` when this call created it; `false` when the key replayed an existing task.
    pub(crate) created: bool,
    /// Resting tasks evicted to make room, ready for `task.expired` events and audit rows.
    pub(crate) evicted: Vec<Task>,
}

/// One task ended by the idle reaper, ready for its audit pair and `task.expired` event.
#[derive(Clone, Debug)]
pub(crate) struct TaskExpiry {
    /// The ended task record (state `expired`).
    pub(crate) task: Task,
    /// Why it expired: the task's own idle-bound sentence, or `capacity`.
    pub(crate) reason: String,
}

/// Bounds shared by the task operations: the per-holder cap and the device-wide cap.
pub(crate) fn task_bounds() -> (usize, usize) {
    (MAX_OPEN_TXNS, MAX_OPEN_TASKS_PER_HOLDER)
}

/// Clamp a `task.list` limit into `1..=TASK_LIST_MAX_LIMIT`, defaulting when absent.
pub(crate) fn list_limit(limit: Option<usize>) -> usize {
    limit
        .unwrap_or(TASK_LIST_DEFAULT_LIMIT)
        .clamp(1, TASK_LIST_MAX_LIMIT)
}

/// Clamp a `task.begin {idle_timeout_ms}` request into `[TASK_IDLE_MIN_MS, TASK_IDLE_MAX_MS]`,
/// defaulting to [`TASK_IDLE_TIMEOUT_MS`]. The capability refuses out-of-range values as
/// arguments before calling the store.
pub(crate) fn idle_timeout_or_default(requested: Option<i64>) -> i64 {
    requested
        .unwrap_or(TASK_IDLE_TIMEOUT_MS)
        .clamp(TASK_IDLE_MIN_MS, TASK_IDLE_MAX_MS)
}

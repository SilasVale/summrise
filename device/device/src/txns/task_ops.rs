//! Task operations: begin/update/end/status/list, session attribution, holder-current binding,
//! detach/attach hooks, capacity eviction and idle expiry — every one under the registry's single
//! lock, so a task, its working transaction, its counters and its sessions move together.
//!
//! The value shapes live in `task.rs`; this module is the collection's behavior. A task's
//! working transaction is the one record its calls ride (`Txn.task = Some(id)`), so the existing
//! audit, receipt, counter and retention machinery keeps working over tasks without a second
//! bookkeeping path.

use std::sync::atomic::Ordering;

use summrise_core::task::{
    validate_key, validate_title, ClientAttribution, Plan, TaskId, TaskOrigin, TaskState,
    TaskTextError, MAX_RETAINED_TASKS, MAX_TASK_SESSIONS,
};
use summrise_core::{Holder, HolderKind, SessionRef, Txn, TxnError, TxnId, TxnState};

use super::registry::Inner;
use super::task::{
    idle_expiry_reason, idle_timeout_or_default, list_limit, task_bounds, Task, TaskBegin,
    TaskError, TaskExpiry, TaskSession, TASK_CAPACITY_REASON,
};
use super::TxnRegistry;

/// The original `task.begin` request a key recorded: the task it opened and the title/plan it
/// was begun with. `task.begin` retries compare against this snapshot, never the task's mutable
/// current fields, so a retry after `task.update` returns the same task instead of a conflict.
#[derive(Clone, Debug)]
pub(crate) struct TaskKey {
    pub(crate) task_id: TaskId,
    pub(crate) title: String,
    pub(crate) plan: Option<Plan>,
}

impl TxnRegistry {
    /// Begin a task and its one working transaction, or replay the one an idempotency key names.
    ///
    /// A refused begin writes nothing: the title/plan/key are validated, resting tasks may be
    /// evicted under capacity pressure (returned in [`TaskBegin::evicted`], already ended), and
    /// only then is the new id and transaction minted. `key` is scoped to `by`: the same key with
    /// the same title and plan returns the existing task (ended or not, while retained); a
    /// different title or plan is [`TaskError::KeyConflict`].
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn begin_task(
        &self,
        by: &Holder,
        title: &str,
        plan: Option<Plan>,
        key: Option<&str>,
        origin: TaskOrigin,
        client: Option<&ClientAttribution>,
        idle_timeout_ms: Option<i64>,
        at_ms: i64,
    ) -> Result<TaskBegin, TaskError> {
        let title = validate_title(title).map_err(TaskError::Text)?;
        let key = match key {
            Some(key) => Some(validate_key(key).map_err(TaskError::Text)?),
            None => None,
        };
        let idle_timeout_ms = idle_timeout_or_default(idle_timeout_ms);
        let mut inner = self.lock();
        if let Some(key) = &key {
            let lookup = (by.clone(), key.clone());
            if let Some(entry) = inner.task_keys.get(&lookup).cloned() {
                if let Some(existing) = inner.tasks.get(&entry.task_id) {
                    // Compare against the ORIGINAL begin request, not the mutable current record:
                    // a retry after task.update with the same key/title/plan is still the same
                    // begin, never a conflict. A different request is a conflict.
                    if entry.title == title && entry.plan == plan {
                        if existing.is_running() {
                            if let Some(task) = inner.tasks.get_mut(&entry.task_id) {
                                task.last_activity_ms = task.last_activity_ms.max(at_ms);
                            }
                        }
                        let task = inner
                            .tasks
                            .get(&entry.task_id)
                            .expect("the record was just read under the same lock")
                            .clone();
                        return Ok(TaskBegin {
                            task,
                            created: false,
                            evicted: Vec::new(),
                        });
                    }
                    return Err(TaskError::KeyConflict);
                }
                // The key named a task the retention window already evicted: forget the stale row.
                inner.task_keys.remove(&lookup);
            }
        }
        let (max_open, per_holder) = task_bounds();
        let mut evicted = Vec::new();
        loop {
            let working = inner.txns.values().filter(|txn| txn.is_working()).count();
            let held = inner
                .tasks
                .values()
                .filter(|task| task.is_running() && task.effective_holder() == by)
                .count();
            let over_holder = held >= per_holder;
            let over_global = working >= max_open;
            if !over_holder && !over_global {
                break;
            }
            // Capacity pressure: evict the oldest resting running task (no in-flight call, not
            // paused, idle >= 5 minutes; auto tasks preferred). A holder cap evicts only that
            // holder's own tasks; the device cap may evict any holder's resting task.
            let scope = over_holder.then_some(by);
            let Some(candidate) = inner.capacity_candidate(scope, at_ms) else {
                return Err(TaskError::TooMany {
                    max_open,
                    per_holder,
                });
            };
            if inner
                .end_record(
                    &candidate.txn,
                    &Holder::panel(),
                    TxnState::Aborted,
                    Some(TASK_CAPACITY_REASON),
                    None,
                    at_ms,
                    true,
                )
                .is_err()
            {
                return Err(TaskError::TooMany {
                    max_open,
                    per_holder,
                });
            }
            if let Some(task) = inner.tasks.get_mut(&candidate.id) {
                task.state = TaskState::Expired;
                task.ended_by = None;
                task.reason = Some(TASK_CAPACITY_REASON.to_owned());
                task.paused = false;
                task.paused_at_ms = None;
                evicted.push(task.clone());
            }
        }
        let seq = self.next_task.fetch_add(1, Ordering::Relaxed);
        let task_id = TaskId::mint(&self.device_prefix, &self.boot, seq);
        let txn_seq = self.next_id.fetch_add(1, Ordering::Relaxed);
        let txn_id = TxnId::new(format!("txn-{}-{txn_seq}", self.boot));
        let txn = Txn::open(txn_id.clone(), &title, by.clone(), None, at_ms, None, None)
            .expect("the task title was validated like a transaction purpose")
            .with_task(task_id.clone());
        let task = Task {
            id: task_id.clone(),
            title,
            plan,
            state: TaskState::Running,
            paused: false,
            paused_at_ms: None,
            origin,
            by: by.clone(),
            handed_to: None,
            handed_over_at_ms: None,
            client: client.cloned(),
            txn: txn_id.clone(),
            started_at_ms: at_ms,
            ended_at_ms: None,
            ended_by: None,
            reason: None,
            current_step: None,
            last_activity_ms: at_ms,
            idle_timeout_ms,
            ai_detached: false,
            detached_at_ms: None,
            in_flight: 0,
            calls: 0,
            failures: 0,
            refusals: 0,
            approvals: 0,
            sessions: Default::default(),
        };
        inner.txns.insert(txn_id.clone(), txn);
        inner.last_used.insert(txn_id, at_ms);
        inner.tasks.insert(task_id.clone(), task.clone());
        if let Some(key) = key {
            inner.task_keys.insert(
                (by.clone(), key),
                TaskKey {
                    task_id: task_id.clone(),
                    title: task.title.clone(),
                    plan: task.plan.clone(),
                },
            );
        }
        Ok(TaskBegin {
            task,
            created: true,
            evicted,
        })
    }

    /// Change a running task's title and/or plan, or refuse when the caller does not hold it.
    ///
    /// `plan` is `None` when the field was absent and `Some(None)` when the caller cleared it with
    /// `[]`. A current step whose index no longer exists resets to `None`.
    pub(crate) fn update_task(
        &self,
        id: &TaskId,
        by: &Holder,
        title: Option<&str>,
        plan: Option<Option<Plan>>,
        at_ms: i64,
    ) -> Result<Task, TaskError> {
        let title = match title {
            Some(title) => Some(validate_title(title).map_err(TaskError::Text)?),
            None => None,
        };
        let mut inner = self.lock();
        let task = inner.tasks.get(id).cloned().ok_or(TaskError::Unknown)?;
        check_task_owner(&task, by)?;
        let task = inner
            .tasks
            .get_mut(id)
            .expect("the record was just read under the same lock");
        if let Some(title) = title {
            task.title = title;
        }
        if let Some(plan) = plan {
            task.plan = plan;
            if let Some(step) = task.current_step {
                if task.plan.as_ref().is_none_or(|steps| step >= steps.len()) {
                    task.current_step = None;
                }
            }
        }
        task.last_activity_ms = task.last_activity_ms.max(at_ms);
        Ok(task.clone())
    }

    /// End a task as `completed` or `aborted`, with an optional reason. Reverts nothing.
    ///
    /// Only the effective holder may end it. The task's working transaction ends in the same
    /// critical section, its holder-current binding is cleared, and it joins the retention
    /// window. Terminal sessions and runs the task owns are kept (operator cleanup); browser
    /// targets are a follow-up attribution hook, closed by the call path when that lands.
    pub(crate) fn end_task(
        &self,
        id: &TaskId,
        by: &Holder,
        state: TaskState,
        reason: Option<&str>,
        at_ms: i64,
    ) -> Result<Task, TaskError> {
        let txn_state = match state {
            TaskState::Completed => TxnState::Committed,
            TaskState::Aborted => TxnState::Aborted,
            _ => return Err(TaskError::Ended { state }),
        };
        let mut inner = self.lock();
        let task = inner.tasks.get(id).cloned().ok_or(TaskError::Unknown)?;
        check_task_owner(&task, by)?;
        inner
            .end_record(&task.txn, by, txn_state, reason, None, at_ms, true)
            .map_err(|error| match error {
                TxnError::Unknown => TaskError::Unknown,
                // Defensive mapping for an already-ended transaction (both reads happen under
                // the same lock today, so this branch is not a live race): answer the task's
                // actual state now, never the pre-call snapshot.
                TxnError::Ended => TaskError::Ended {
                    state: inner.tasks.get(id).map_or(task.state, |task| task.state),
                },
                _ => TaskError::NotOwned,
            })?;
        if reason.is_some() {
            if let Some(task) = inner.tasks.get_mut(id) {
                task.reason = reason.map(str::to_owned);
            }
        }
        Ok(inner
            .tasks
            .get(id)
            .expect("the ending kept the record")
            .clone())
    }

    /// Read a task the caller holds. Reading a running task renews its activity clock.
    pub(crate) fn status_task(
        &self,
        id: &TaskId,
        by: &Holder,
        at_ms: i64,
    ) -> Result<Task, TaskError> {
        let mut inner = self.lock();
        let task = inner.tasks.get(id).cloned().ok_or(TaskError::Unknown)?;
        check_task_reader(&task, by)?;
        if task.is_running() {
            if let Some(task) = inner.tasks.get_mut(id) {
                task.last_activity_ms = task.last_activity_ms.max(at_ms);
            }
        }
        Ok(inner
            .tasks
            .get(id)
            .expect("the record was just read under the same lock")
            .clone())
    }

    /// Renew a task's activity clock and record the plan step the call named, answering the
    /// updated record. Called by the call gate once ownership and the step were validated.
    pub(crate) fn touch_task_step(
        &self,
        id: &TaskId,
        step: Option<usize>,
        at_ms: i64,
    ) -> Option<Task> {
        let mut inner = self.lock();
        let task = inner.tasks.get_mut(id)?;
        // A handed-over task is still being worked — by its new effective holder (panel) — so a
        // bound call records its step and renews activity; only an ended task never changes.
        if !task.state.is_ended() {
            task.last_activity_ms = task.last_activity_ms.max(at_ms);
            if let Some(step) = step {
                task.current_step = Some(step);
            }
        }
        Some(task.clone())
    }

    /// The tasks the caller holds, newest first, at most `limit`.
    pub(crate) fn list_tasks(&self, by: &Holder, limit: Option<usize>) -> Vec<Task> {
        let limit = list_limit(limit);
        let inner = self.lock();
        let mut tasks: Vec<Task> = inner
            .tasks
            .values()
            .filter(|task| task.effective_holder() == by)
            .cloned()
            .collect();
        tasks.sort_by(|left, right| {
            right
                .started_at_ms
                .cmp(&left.started_at_ms)
                .then_with(|| right.id.cmp(&left.id))
        });
        tasks.truncate(limit);
        tasks
    }

    /// One task by id, live or retained, without an ownership check (the gate checks ownership).
    pub(crate) fn task(&self, id: &TaskId) -> Option<Task> {
        self.lock().tasks.get(id).cloned()
    }

    /// Every task current in memory, newest first (page reads and tests).
    pub(crate) fn tasks(&self) -> Vec<Task> {
        let inner = self.lock();
        let mut tasks: Vec<Task> = inner.tasks.values().cloned().collect();
        tasks.sort_by(|left, right| {
            right
                .started_at_ms
                .cmp(&left.started_at_ms)
                .then_with(|| right.id.cmp(&left.id))
        });
        tasks
    }

    /// Drop ended tasks named by `ids` from the in-memory task list and every task-side binding
    /// (idempotency keys and session attribution). Running and handed-over tasks are never
    /// removed, and unknown ids are ignored; returns the ids that were actually removed. The
    /// task's transaction and the audit rows stay untouched: this only clears the page's retained
    /// record list.
    pub(crate) fn remove_ended_tasks(&self, ids: &[TaskId]) -> Vec<TaskId> {
        let mut inner = self.lock();
        let mut removed = Vec::new();
        for id in ids {
            let ended = inner
                .tasks
                .get(id)
                .is_some_and(|task| task.state.is_ended());
            if !ended {
                continue;
            }
            inner.tasks.remove(id);
            inner.ended_tasks.retain(|ended| ended != id);
            inner.task_keys.retain(|_, key| &key.task_id != id);
            inner.task_sessions.retain(|_, task| task != id);
            inner.holder_tasks.retain(|_, task| task != id);
            removed.push(id.clone());
        }
        removed
    }

    /// The task a named terminal session belongs to, when it carries one.
    pub(crate) fn session_task(&self, session: &SessionRef) -> Option<TaskId> {
        self.lock().task_sessions.get(session).cloned()
    }

    /// Attribute a session or live object to a task and record it in the task's session map.
    ///
    /// Idempotent for the same session id. When the task already holds [`MAX_TASK_SESSIONS`]
    /// entries, a new session is refused rather than growing the record.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn attach_session(
        &self,
        task_id: &TaskId,
        session: &SessionRef,
        kind: &'static str,
        tool: &str,
        holder: &Holder,
        at_ms: i64,
    ) -> Result<(), TaskError> {
        let mut inner = self.lock();
        let Some(task) = inner.tasks.get(task_id) else {
            return Err(TaskError::Unknown);
        };
        if task.state.is_ended() {
            return Err(TaskError::Ended { state: task.state });
        }
        if task.effective_holder() != holder {
            // F3a: the operator's own doors (local page / legacy console) may attach sessions to
            // a paused task — pause is the operator's state, the AI holder cannot act on it, and
            // the page is exempt. The former AI owner of a handed-over task is still refused.
            let operator_on_paused = task.paused
                && task.state == TaskState::Running
                && matches!(holder.kind, HolderKind::Panel | HolderKind::Console);
            // A handed-over task accepts new sessions only from its effective holder (the
            // operator continuing the work); the former AI owner is told the task was handed
            // over, and anyone else is not the owner.
            if task.handed_to.is_some() && task.by == *holder {
                return Err(TaskError::HandedOver);
            }
            if !operator_on_paused {
                return Err(TaskError::NotOwned);
            }
        }
        // A session belongs to at most one task: never re-attribute a session another task owns.
        if let Some(existing) = inner.task_sessions.get(session) {
            if existing != task_id {
                return Err(TaskError::NotOwned);
            }
        }
        if task.sessions.contains_key(session.as_str()) {
            inner.task_sessions.insert(session.clone(), task_id.clone());
            return Ok(());
        }
        if task.sessions.len() >= MAX_TASK_SESSIONS {
            return Err(TaskError::TooManySessions {
                max: MAX_TASK_SESSIONS,
            });
        }
        let task = inner
            .tasks
            .get_mut(task_id)
            .expect("the record was just read under the same lock");
        task.sessions.insert(
            session.as_str().to_owned(),
            TaskSession {
                id: session.as_str().to_owned(),
                kind,
                tool: tool.to_owned(),
                holder: holder.clone(),
                started_at_ms: at_ms,
                state: "open",
            },
        );
        inner.task_sessions.insert(session.clone(), task_id.clone());
        Ok(())
    }

    /// Mark a previously attributed session closed; answers the task and the session record so
    /// the caller can publish `task.session`.
    pub(crate) fn close_task_session(&self, session: &SessionRef) -> Option<(TaskId, TaskSession)> {
        let mut inner = self.lock();
        let task_id = inner.task_sessions.get(session)?.clone();
        let task = inner.tasks.get_mut(&task_id)?;
        let entry = task.sessions.get_mut(session.as_str())?;
        if entry.state == "closed" {
            return None;
        }
        entry.state = "closed";
        Some((task_id, entry.clone()))
    }

    /// The task a stateless AI door's holder is currently working under ("holder-current").
    ///
    /// Only an open task the holder still effectively holds answers; an ended or handed-over
    /// task answers `None` so the next bare call begins or inherits a fresh context.
    pub(crate) fn holder_current(&self, holder: &Holder) -> Option<TaskId> {
        let inner = self.lock();
        let id = inner.holder_tasks.get(holder)?;
        inner
            .tasks
            .get(id)
            .filter(|task| task.is_running() && task.effective_holder() == holder)
            .map(|task| task.id.clone())
    }

    /// Bind a task as a holder's current task (stateless doors and `task.begin`).
    pub(crate) fn set_holder_current(&self, holder: &Holder, task_id: &TaskId) {
        let mut inner = self.lock();
        if inner
            .tasks
            .get(task_id)
            .is_some_and(|task| task.effective_holder() == holder && !task.state.is_ended())
        {
            inner.holder_tasks.insert(holder.clone(), task_id.clone());
        }
    }

    /// Clear a holder's current binding when it names `task_id` (end/expiry).
    pub(crate) fn clear_holder_current(&self, holder: &Holder, task_id: &TaskId) {
        let mut inner = self.lock();
        if inner.holder_tasks.get(holder) == Some(task_id) {
            inner.holder_tasks.remove(holder);
        }
    }

    /// Record that a task-bound call has begun (capacity eviction never touches an in-flight task).
    pub(crate) fn task_call_started(&self, txn: &TxnId) {
        let mut inner = self.lock();
        let task_id = inner.txns.get(txn).and_then(|txn| txn.task().cloned());
        if let Some(task_id) = task_id {
            if let Some(task) = inner.tasks.get_mut(&task_id) {
                task.in_flight = task.in_flight.saturating_add(1);
            }
        }
    }

    /// Record that a task-bound call has finished.
    pub(crate) fn task_call_finished(&self, txn: &TxnId) {
        let mut inner = self.lock();
        let task_id = inner.txns.get(txn).and_then(|txn| txn.task().cloned());
        if let Some(task_id) = task_id {
            if let Some(task) = inner.tasks.get_mut(&task_id) {
                task.in_flight = task.in_flight.saturating_sub(1);
            }
        }
    }

    /// Observe that the AI connection left a running task: a resumable flag, never a state
    /// change. Answers the updated record so the caller can publish `task.detached`.
    pub(crate) fn mark_task_detached(&self, id: &TaskId, at_ms: i64) -> Option<Task> {
        let mut inner = self.lock();
        let task = inner.tasks.get_mut(id)?;
        if !task.is_running() {
            return None;
        }
        task.ai_detached = true;
        task.detached_at_ms = Some(at_ms);
        Some(task.clone())
    }

    /// Observe that the same holder resumed the task: clear the detached flag, renew activity and
    /// answer the updated record so the caller can publish `task.attached`.
    pub(crate) fn mark_task_attached(&self, id: &TaskId, at_ms: i64) -> Option<Task> {
        let mut inner = self.lock();
        let task = inner.tasks.get_mut(id)?;
        if !task.is_running() {
            return None;
        }
        task.ai_detached = false;
        task.detached_at_ms = None;
        task.last_activity_ms = task.last_activity_ms.max(at_ms);
        Some(task.clone())
    }

    /// Set or clear a running task's operator pause flag (D5: a flag on `running`). Only the
    /// operator's page routes call this; the pause gate reads `task.paused`. Pausing/clearing does
    /// not renew the idle clock. Answers the updated record.
    pub(crate) fn set_task_paused(
        &self,
        id: &TaskId,
        paused: bool,
        at_ms: i64,
    ) -> Result<Task, TaskError> {
        let mut inner = self.lock();
        let task = inner.tasks.get_mut(id).ok_or(TaskError::Unknown)?;
        if task.state.is_ended() {
            return Err(TaskError::Ended { state: task.state });
        }
        if task.state == TaskState::HandedOver {
            return Err(TaskError::HandedOver);
        }
        task.paused = paused;
        task.paused_at_ms = paused.then_some(at_ms);
        Ok(task.clone())
    }

    /// Hand a running task's sessions to the operator's effective holder: both pause flags clear
    /// and the state becomes `handed_over` with `handed_to` set (the AI cannot resume or reclaim
    /// it; the effective holder is now `to`). The working transaction stays working — only
    /// session/ownership transfer happens here, never a task end. Answers the updated record.
    pub(crate) fn handover_task(
        &self,
        id: &TaskId,
        to: &Holder,
        at_ms: i64,
    ) -> Result<Task, TaskError> {
        let mut inner = self.lock();
        let task = inner.tasks.get_mut(id).ok_or(TaskError::Unknown)?;
        if task.state.is_ended() {
            return Err(TaskError::Ended { state: task.state });
        }
        if task.state == TaskState::HandedOver {
            return Err(TaskError::HandedOver);
        }
        task.state = TaskState::HandedOver;
        task.handed_to = Some(to.clone());
        task.handed_over_at_ms = Some(at_ms);
        task.paused = false;
        task.paused_at_ms = None;
        task.last_activity_ms = task.last_activity_ms.max(at_ms);
        // A handed-over task is not an AI door's current task anymore; a later resume binds
        // explicitly via `_meta.task` / `task.begin.key` / a task-bound call.
        let id = task.id.clone();
        inner.holder_tasks.retain(|_, current| current != &id);
        Ok(inner
            .tasks
            .get(&id)
            .expect("the handover kept the record")
            .clone())
    }

    /// Return a handed-over task to its AI holder (`by`) and resume it: state `running`,
    /// `handed_to` cleared, pause flags cleared, activity renewed so the resumed task is not
    /// immediately idle-expired. Answers the updated record.
    pub(crate) fn handback_task(&self, id: &TaskId, at_ms: i64) -> Result<Task, TaskError> {
        let mut inner = self.lock();
        let task = inner.tasks.get_mut(id).ok_or(TaskError::Unknown)?;
        if task.state.is_ended() {
            return Err(TaskError::Ended { state: task.state });
        }
        if task.state != TaskState::HandedOver {
            return Err(TaskError::Ended { state: task.state });
        }
        task.state = TaskState::Running;
        task.handed_to = None;
        task.handed_over_at_ms = None;
        task.paused = false;
        task.paused_at_ms = None;
        task.last_activity_ms = task.last_activity_ms.max(at_ms);
        Ok(task.clone())
    }

    /// End a task from the operator's page as `completed` or `aborted`, with an optional reason.
    /// The task's working transaction ends in the same critical section and the task joins the
    /// retention window; terminal sessions and runs stay live for operator cleanup, while the
    /// operator's HTTP route closes browser targets. A running task must already be paused (or
    /// handed over), so the end is a deliberate two-step operator action.
    pub(crate) fn end_task_by_operator(
        &self,
        id: &TaskId,
        state: TaskState,
        reason: Option<&str>,
        at_ms: i64,
    ) -> Result<Task, TaskError> {
        let txn_state = match state {
            TaskState::Completed => TxnState::Committed,
            TaskState::Aborted => TxnState::Aborted,
            _ => return Err(TaskError::Ended { state }),
        };
        let mut inner = self.lock();
        let task = inner.tasks.get(id).cloned().ok_or(TaskError::Unknown)?;
        if task.state.is_ended() {
            return Err(TaskError::Ended { state: task.state });
        }
        if task.state == TaskState::Running && !task.paused {
            return Err(TaskError::Paused {
                state: task.state,
                retryable: true,
            });
        }
        inner
            .end_record(
                &task.txn,
                &Holder::panel(),
                txn_state,
                reason,
                None,
                at_ms,
                true,
            )
            .map_err(|error| match error {
                TxnError::Unknown => TaskError::Unknown,
                TxnError::Ended => TaskError::Ended {
                    state: inner.tasks.get(id).map_or(task.state, |task| task.state),
                },
                _ => TaskError::NotOwned,
            })?;
        Ok(inner
            .tasks
            .get(id)
            .expect("the operator end kept the record")
            .clone())
    }

    /// Discard an auto task created for a call that never ran (argument rejection after
    /// `adopt_auto_task`, an audit-gate failure, or a pre-dispatch cancellation): remove the task
    /// and its working transaction from the live registry, detach every session attributed to it
    /// (the rollback happens before any capability side effect, so an attached session is only
    /// the caller's own pre-existing unbound session adopted for the call), clear any
    /// holder-current binding, and answer whether a task was discarded. Only an `origin=auto`
    /// task is eligible; a task that has done work is not discarded.
    pub(crate) fn discard_auto_task(&self, id: &TaskId) -> bool {
        let mut inner = self.lock();
        let Some(task) = inner.tasks.get(id) else {
            return false;
        };
        if task.origin != TaskOrigin::Auto {
            return false;
        }
        let txn_id = task.txn.clone();
        inner.tasks.remove(id);
        inner.txns.remove(&txn_id);
        inner.last_used.remove(&txn_id);
        inner.task_keys.retain(|_, key| &key.task_id != id);
        // Detach the caller's own session adopted before the refusal: the session itself stays
        // live and unbound, not orphaned behind a task that no longer exists.
        inner.task_sessions.retain(|_, task| task != id);
        inner.holder_tasks.retain(|_, current| current != id);
        inner.ended_tasks.retain(|ended| ended != id);
        true
    }

    /// Retire a full automatic task so its holder's next bare call can continue in a fresh
    /// automatic task instead of being refused with `too_many_sessions`.
    ///
    /// Narrow on purpose: only an `origin=auto` task, running, unpaused, owned by `holder`, with
    /// no call in flight and at least [`MAX_TASK_SESSIONS`] attributed, is retired. It ends as
    /// `expired` with `reason` (the caller writes the `task.expired` audit row and event) and any
    /// holder-current binding is cleared. Any other state returns `None`, so the caller keeps the
    /// ordinary `too_many_sessions` refusal.
    ///
    /// The caller resolved this task from its connection/holder-current slot. The registry does
    /// not require that mapping here: a stateful `/mcp` connection keeps its current task on the
    /// session handle, not in the stateless holder-current slot.
    pub(crate) fn retire_full_auto_task(
        &self,
        id: &TaskId,
        holder: &Holder,
        reason: &str,
        at_ms: i64,
    ) -> Option<Task> {
        let mut inner = self.lock();
        let task = inner.tasks.get(id)?.clone();
        if task.origin != TaskOrigin::Auto
            || task.state != TaskState::Running
            || task.paused
            || task.effective_holder() != holder
            || task.in_flight != 0
            || task.sessions.len() < MAX_TASK_SESSIONS
        {
            return None;
        }
        inner
            .end_record(
                &task.txn,
                &Holder::panel(),
                TxnState::Aborted,
                Some(reason),
                None,
                at_ms,
                true,
            )
            .ok()?;
        if let Some(task) = inner.tasks.get_mut(id) {
            task.state = TaskState::Expired;
            task.ended_by = None;
            task.paused = false;
            task.paused_at_ms = None;
            task.reason = Some(reason.to_owned());
        }
        inner.holder_tasks.retain(|_, current| current != id);
        inner.tasks.get(id).cloned()
    }

    /// End running tasks whose idle bound has elapsed (paused and `handed_over` are skipped), and
    /// return them for the reaper's audit rows and `task.expired` events.
    ///
    /// The task's working transaction is aborted with the task's own idle-bound reason (the
    /// reason sentence names that task's `idle_timeout_ms`, never a fixed duration), its state
    /// becomes `expired`, its session bindings stay readable for `task_ended` refusals, and it
    /// joins the retention window.
    pub(crate) fn expire_idle_tasks(&self, now_ms: i64) -> Vec<TaskExpiry> {
        let mut inner = self.lock();
        let idle: Vec<(TaskId, String)> = inner
            .tasks
            .values()
            .filter(|task| {
                task.state == TaskState::Running
                    && !task.paused
                    && task.in_flight == 0
                    && task.idle_expires_at_ms() <= now_ms
            })
            .map(|task| (task.id.clone(), idle_expiry_reason(task.idle_timeout_ms)))
            .collect();
        let mut expired = Vec::new();
        for (id, reason) in idle {
            let Some(task) = inner.tasks.get(&id).cloned() else {
                continue;
            };
            if inner
                .end_record(
                    &task.txn,
                    &Holder::panel(),
                    TxnState::Aborted,
                    Some(&reason),
                    None,
                    now_ms,
                    true,
                )
                .is_err()
            {
                continue;
            }
            if let Some(task) = inner.tasks.get_mut(&id) {
                task.state = TaskState::Expired;
                task.ended_by = None;
                task.paused = false;
                task.paused_at_ms = None;
                task.reason = Some(reason.clone());
            }
            if let Some(task) = inner.tasks.get(&id) {
                expired.push(TaskExpiry {
                    task: task.clone(),
                    reason,
                });
            }
        }
        expired
    }
}

/// The write ownership rule shared by every mutating task operation and the call gate.
///
/// * an ended task answers `task_ended`;
/// * the effective holder may act, except an AI holder on a paused task, which answers
///   `task_paused` (`retryable: true`, `retry_after_ms`);
/// * a former owner of a handed-over task answers `task_handed_over`;
/// * an operator door (`panel`/`console`) standing at the machine may still end/update a paused
///   task (pause is the operator's own state);
/// * anyone else answers `task_not_owned`.
pub(crate) fn check_task_owner(task: &Task, by: &Holder) -> Result<(), TaskError> {
    if task.state.is_ended() {
        return Err(TaskError::Ended { state: task.state });
    }
    let operator = is_operator_door(by);
    if task.effective_holder() == by {
        if task.paused && !operator {
            return Err(TaskError::Paused {
                state: task.state,
                retryable: true,
            });
        }
        return Ok(());
    }
    if task.handed_to.is_some() && task.by == *by {
        return Err(TaskError::HandedOver);
    }
    if task.paused && operator {
        return Ok(());
    }
    Err(TaskError::NotOwned)
}

/// The read ownership rule (`task.status`): the effective holder reads a running or retained
/// ended task; a former owner reads a handed-over/ended task as history; foreign holders get
/// `task_not_owned` on a running task and `task_ended` on a retained ended one. Paused reads are
/// allowed for the AI holder (it must be able to see `paused: true`) and for the operator.
pub(crate) fn check_task_reader(task: &Task, by: &Holder) -> Result<(), TaskError> {
    if task.state.is_ended() {
        if task.effective_holder() == by || task.by == *by {
            return Ok(());
        }
        return Err(TaskError::Ended { state: task.state });
    }
    if task.effective_holder() == by || is_operator_door(by) {
        return Ok(());
    }
    if task.handed_to.is_some() && task.by == *by {
        return Err(TaskError::HandedOver);
    }
    Err(TaskError::NotOwned)
}

/// A door standing at the machine's own operator surface (`panel` local page, `console` legacy
/// operator page). Not a bypass for tasks in general: it only matters for pause (operator's state).
fn is_operator_door(by: &Holder) -> bool {
    matches!(by.kind, HolderKind::Panel | HolderKind::Console)
}

impl Inner {
    /// Pick a resting task capacity pressure may evict: running, not paused, no call in flight,
    /// idle at least [`summrise_core::task::TASK_CAPACITY_EVICT_IDLE_MS`], auto tasks preferred, then
    /// the oldest activity. `holder` restricts the search to one holder's tasks (per-holder cap).
    fn capacity_candidate(&self, holder: Option<&Holder>, at_ms: i64) -> Option<Task> {
        let cutoff = at_ms.saturating_sub(summrise_core::task::TASK_CAPACITY_EVICT_IDLE_MS);
        self.tasks
            .values()
            .filter(|task| {
                task.state == TaskState::Running
                    && !task.paused
                    && task.in_flight == 0
                    && task.last_activity_ms <= cutoff
            })
            .filter(|task| holder.is_none_or(|holder| task.effective_holder() == holder))
            .min_by(|left, right| {
                let left_auto = left.origin == TaskOrigin::Auto;
                let right_auto = right.origin == TaskOrigin::Auto;
                (!left_auto)
                    .cmp(&(!right_auto))
                    .then_with(|| left.last_activity_ms.cmp(&right.last_activity_ms))
                    .then_with(|| left.id.cmp(&right.id))
            })
            .cloned()
    }

    /// Record that a task's working transaction ended, keeping the task state, clocks and
    /// retention in step. Called by `end_record` under the registry lock.
    pub(super) fn mark_task_ended(
        &mut self,
        id: &TaskId,
        state: TaskState,
        by: Option<&Holder>,
        reason: Option<&str>,
        at_ms: i64,
    ) {
        if let Some(task) = self.tasks.get_mut(id) {
            task.state = state;
            task.ended_at_ms = Some(at_ms);
            task.ended_by = by.cloned();
            task.reason = reason.map(str::to_owned);
            task.paused = false;
            task.paused_at_ms = None;
            task.in_flight = 0;
        }
        self.holder_tasks.retain(|_, current| current != id);
        if !self.ended_tasks.contains(id) {
            self.ended_tasks.push_back(id.clone());
        }
        self.evict_tasks();
    }

    /// Evict the oldest retained ended tasks past [`MAX_RETAINED_TASKS`], with their key and
    /// session bindings. An evicted task and id answer `task_unknown`.
    pub(super) fn evict_tasks(&mut self) {
        while self.ended_tasks.len() > MAX_RETAINED_TASKS {
            let Some(oldest) = self.ended_tasks.pop_front() else {
                break;
            };
            self.tasks.remove(&oldest);
            self.task_keys.retain(|_, key| key.task_id != oldest);
            self.task_sessions.retain(|_, task| task != &oldest);
        }
    }
}

/// The text error a begin/update can carry (title/key validation); mapped to `-32602` by the
/// capability's argument parse.
impl From<TaskTextError> for TaskError {
    fn from(error: TaskTextError) -> TaskError {
        TaskError::Text(error)
    }
}

#[cfg(test)]
impl TxnRegistry {
    /// Test-only handover hook: move a task to `handed_over` for `to`, as the operator takeover
    /// flow will. Kept here so call-path tests can exercise the handover ownership matrix before
    /// the operator endpoints land.
    pub(crate) fn hand_over_task(&self, id: &TaskId, to: &Holder) {
        let mut inner = self.inner.lock().unwrap();
        let task = inner.tasks.get_mut(id).expect("the task exists");
        task.state = TaskState::HandedOver;
        task.handed_to = Some(to.clone());
        task.handed_over_at_ms = Some(task.last_activity_ms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::txns::TxnRegistry;
    use summrise_core::task::{
        parse_plan_input, MAX_TASK_SESSIONS, TASK_IDLE_MAX_MS, TASK_IDLE_MIN_MS,
        TASK_IDLE_TIMEOUT_MS,
    };
    use summrise_core::TxnError;

    fn reg() -> TxnRegistry {
        TxnRegistry::new("test-boot")
    }

    fn holder(caller: &str) -> Holder {
        Holder::direct_token("tok-1", caller)
    }

    fn begin(
        reg: &TxnRegistry,
        by: &Holder,
        title: &str,
        plan: Option<Plan>,
        key: Option<&str>,
        origin: TaskOrigin,
        timeout: Option<i64>,
        at: i64,
    ) -> Result<TaskBegin, TaskError> {
        reg.begin_task(by, title, plan, key, origin, None, timeout, at)
    }

    fn set_paused(reg: &TxnRegistry, id: &TaskId, paused: bool) {
        reg.inner
            .lock()
            .unwrap()
            .tasks
            .get_mut(id)
            .expect("the task exists")
            .paused = paused;
    }

    fn hand_over(reg: &TxnRegistry, id: &TaskId, to: &Holder) {
        let mut inner = reg.inner.lock().unwrap();
        let task = inner.tasks.get_mut(id).expect("the task exists");
        task.state = TaskState::HandedOver;
        task.handed_to = Some(to.clone());
        task.handed_over_at_ms = Some(task.last_activity_ms);
    }

    /// B4: the idempotency key compares the ORIGINAL begin request, so a retry after
    /// `task.update` returns the same task (its current record), not `task_key_conflict`; a
    /// replay of an ended task returns the retained record without creating a new task.
    #[test]
    fn key_replay_uses_the_original_begin_request_and_never_duplicates_after_update_or_end() {
        let reg = reg();
        let h = Holder::install();
        let first = begin(
            &reg,
            &h,
            "Fix checkout",
            None,
            Some("key-1"),
            TaskOrigin::Api,
            None,
            1_000,
        )
        .unwrap();
        assert!(first.created);
        let plan = parse_plan_input(&serde_json::json!(["Read code", "Patch"])).unwrap();
        let updated = reg
            .update_task(
                &first.task.id,
                &h,
                Some("Fix checkout and pay"),
                Some(plan.clone()),
                2_000,
            )
            .unwrap();
        assert_eq!(updated.title, "Fix checkout and pay");

        // The original begin request is replayed: same task, current (updated) record, no event.
        let replay = begin(
            &reg,
            &h,
            "Fix checkout",
            None,
            Some("key-1"),
            TaskOrigin::Api,
            None,
            3_000,
        )
        .unwrap();
        assert!(!replay.created, "a replay creates nothing");
        assert_eq!(replay.task.id, first.task.id);
        assert_eq!(replay.task.title, "Fix checkout and pay");

        // A different request under the same key is still a conflict.
        let conflict = begin(
            &reg,
            &h,
            "Something else",
            None,
            Some("key-1"),
            TaskOrigin::Api,
            None,
            3_100,
        )
        .unwrap_err();
        assert_eq!(conflict, TaskError::KeyConflict);
        let plan_conflict = begin(
            &reg,
            &h,
            "Fix checkout",
            plan.clone(),
            Some("key-1"),
            TaskOrigin::Api,
            None,
            3_200,
        )
        .unwrap_err();
        assert_eq!(plan_conflict, TaskError::KeyConflict);

        // The same key from another holder is that holder's own task.
        let other = holder("caller-b");
        let separate = begin(
            &reg,
            &other,
            "Fix checkout",
            None,
            Some("key-1"),
            TaskOrigin::Api,
            None,
            4_000,
        )
        .unwrap();
        assert!(separate.created);
        assert_ne!(separate.task.id, first.task.id);

        // Ended task replay returns the retained record; no new task is minted.
        reg.end_task(
            &first.task.id,
            &h,
            TaskState::Completed,
            Some("done"),
            5_000,
        )
        .unwrap();
        let replay_ended = begin(
            &reg,
            &h,
            "Fix checkout",
            None,
            Some("key-1"),
            TaskOrigin::Api,
            None,
            6_000,
        )
        .unwrap();
        assert!(!replay_ended.created);
        assert_eq!(replay_ended.task.id, first.task.id);
        assert_eq!(replay_ended.task.state, TaskState::Completed);
        assert_eq!(reg.tasks().len(), 2, "no duplicate task was minted");
    }

    /// B3: the effective holder reads a retained ended/expired task; a foreign holder gets
    /// `task_ended`; `task.list` includes the ended record; an evicted task is `task_unknown`.
    #[test]
    fn status_reads_retained_ended_tasks_and_refuses_foreign_readers() {
        let reg = reg();
        let h = Holder::install();
        let other = holder("caller-other");
        let task = begin(
            &reg,
            &h,
            "Read me",
            None,
            None,
            TaskOrigin::Api,
            None,
            1_000,
        )
        .unwrap()
        .task;
        // Running: foreign read is not_owned, owner reads.
        assert_eq!(
            reg.status_task(&task.id, &other, 1_500).unwrap_err(),
            TaskError::NotOwned
        );
        assert!(reg.status_task(&task.id, &h, 1_500).is_ok());

        let ended = reg
            .end_task(&task.id, &h, TaskState::Aborted, Some("stopped"), 2_000)
            .unwrap();
        assert_eq!(ended.state, TaskState::Aborted);
        let read = reg.status_task(&task.id, &h, 2_500).unwrap();
        assert_eq!(read.state, TaskState::Aborted);
        assert_eq!(read.reason.as_deref(), Some("stopped"));
        assert!(read.ended_at_ms.is_some());
        assert_eq!(
            reg.status_task(&task.id, &other, 2_500).unwrap_err(),
            TaskError::Ended {
                state: TaskState::Aborted
            }
        );
        assert_eq!(
            reg.update_task(&task.id, &h, Some("no"), None, 2_600)
                .unwrap_err(),
            TaskError::Ended {
                state: TaskState::Aborted
            }
        );
        assert_eq!(reg.list_tasks(&h, None).len(), 1);
        assert!(reg.list_tasks(&other, None).is_empty());

        // Expired by idle bound: same read rules.
        let expiring = begin(
            &reg,
            &h,
            "Expire me",
            None,
            None,
            TaskOrigin::Auto,
            None,
            1_000,
        )
        .unwrap()
        .task;
        let expired = reg.expire_idle_tasks(1_000 + TASK_IDLE_TIMEOUT_MS + 1);
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].task.id, expiring.id);
        let read = reg.status_task(&expiring.id, &h, 2_000_000).unwrap();
        assert_eq!(read.state, TaskState::Expired);

        // A malformed/unknown id is task_unknown.
        assert_eq!(
            reg.status_task(&TaskId::new("task-unknown"), &h, 1_000)
                .unwrap_err(),
            TaskError::Unknown
        );
    }

    #[test]
    fn remove_ended_tasks_drops_only_the_named_ended_records() {
        let reg = reg();
        let h = Holder::install();
        let running = begin(
            &reg,
            &h,
            "Running",
            None,
            None,
            TaskOrigin::Api,
            None,
            1_000,
        )
        .unwrap()
        .task;
        let ended = begin(
            &reg,
            &h,
            "Ended",
            None,
            Some("key-ended"),
            TaskOrigin::Api,
            None,
            1_100,
        )
        .unwrap()
        .task;
        reg.end_task(&ended.id, &h, TaskState::Completed, None, 1_200)
            .unwrap();
        let handed = begin(
            &reg,
            &h,
            "Handed over",
            None,
            None,
            TaskOrigin::Api,
            None,
            1_250,
        )
        .unwrap()
        .task;
        hand_over(&reg, &handed.id, &holder("caller-b"));

        let removed = reg.remove_ended_tasks(&[
            running.id.clone(),
            ended.id.clone(),
            handed.id.clone(),
            TaskId::new("task-unknown"),
        ]);
        assert_eq!(removed, vec![ended.id.clone()]);
        assert!(reg.task(&ended.id).is_none());
        assert!(reg.task(&running.id).is_some());
        assert!(reg.task(&handed.id).is_some());
        assert_eq!(reg.tasks().len(), 2);

        // The record's idempotency key goes with it: the same key opens a fresh task.
        let again = begin(
            &reg,
            &h,
            "Ended",
            None,
            Some("key-ended"),
            TaskOrigin::Api,
            None,
            1_300,
        )
        .unwrap();
        assert!(again.created);
        assert_ne!(again.task.id, ended.id);

        // A running task cannot be cleared; once ended it can.
        reg.end_task(&running.id, &h, TaskState::Aborted, None, 1_400)
            .unwrap();
        assert_eq!(
            reg.remove_ended_tasks(std::slice::from_ref(&running.id)),
            vec![running.id.clone()]
        );
        assert!(reg.task(&running.id).is_none());
    }

    /// H1: pause and handover are enforced by the store: AI holder gets `task_paused` /
    /// `task_handed_over`; the effective holder (even a non-owner after handover) can end;
    /// foreign holders get `task_not_owned`; the operator can act on a paused task.
    #[test]
    fn pause_and_handover_are_enforced_and_the_effective_holder_can_end_without_may_end() {
        let reg = reg();
        let ai = Holder::install();
        let op = Holder::panel();
        let other = holder("someone-else");
        let task = begin(
            &reg,
            &ai,
            "Pausable",
            None,
            None,
            TaskOrigin::Api,
            None,
            1_000,
        )
        .unwrap()
        .task;

        set_paused(&reg, &task.id, true);
        assert_eq!(
            reg.update_task(&task.id, &ai, Some("renamed"), None, 1_100)
                .unwrap_err(),
            TaskError::Paused {
                state: TaskState::Running,
                retryable: true
            }
        );
        assert_eq!(
            reg.end_task(&task.id, &ai, TaskState::Completed, None, 1_100)
                .unwrap_err(),
            TaskError::Paused {
                state: TaskState::Running,
                retryable: true
            }
        );
        // The AI may still read its paused task; the operator may act on it.
        assert!(reg.status_task(&task.id, &ai, 1_150).is_ok());
        assert!(reg.status_task(&task.id, &op, 1_150).is_ok());
        assert!(reg
            .update_task(&task.id, &op, Some("operator note"), None, 1_200)
            .is_ok());
        assert_eq!(
            reg.update_task(&task.id, &other, Some("x"), None, 1_200)
                .unwrap_err(),
            TaskError::NotOwned
        );

        // Handover to a non-owner holder (a token): the former owner is refused with
        // task_handed_over, the new effective holder may read/update/end even though legacy
        // `may_end` would refuse it, and a third holder is task_not_owned.
        let recipient = holder("recipient");
        set_paused(&reg, &task.id, false);
        hand_over(&reg, &task.id, &recipient);
        assert_eq!(
            reg.update_task(&task.id, &ai, Some("x"), None, 1_300)
                .unwrap_err(),
            TaskError::HandedOver
        );
        assert_eq!(
            reg.end_task(&task.id, &ai, TaskState::Aborted, None, 1_300)
                .unwrap_err(),
            TaskError::HandedOver
        );
        assert_eq!(
            reg.status_task(&task.id, &ai, 1_300).unwrap_err(),
            TaskError::HandedOver
        );
        assert_eq!(
            reg.status_task(&task.id, &other, 1_300).unwrap_err(),
            TaskError::NotOwned
        );
        assert_eq!(
            reg.update_task(&task.id, &other, Some("x"), None, 1_300)
                .unwrap_err(),
            TaskError::NotOwned
        );
        assert_eq!(
            reg.update_task(&task.id, &recipient, Some("mine now"), None, 1_400)
                .unwrap()
                .title,
            "mine now"
        );
        let ended = reg
            .end_task(
                &task.id,
                &recipient,
                TaskState::Completed,
                Some("handled"),
                1_500,
            )
            .unwrap();
        assert_eq!(ended.state, TaskState::Completed);
        assert_eq!(ended.ended_by, Some(recipient.clone()));
        // After ending, the former creator may read the retained record too.
        assert!(reg.status_task(&task.id, &ai, 1_600).is_ok());
    }

    /// B2: legacy `TxnRegistry::end` (`txn.commit`/`txn.abort`) never ends a task transaction:
    /// it refuses, leaves the txn working and the task running, and only `task.end` ends it.
    #[test]
    fn legacy_end_never_ends_a_task_transaction() {
        let reg = reg();
        let h = Holder::install();
        let task = begin(
            &reg,
            &h,
            "Legacy cannot end",
            None,
            None,
            TaskOrigin::Api,
            None,
            1_000,
        )
        .unwrap()
        .task;
        for by in [h.clone(), Holder::panel(), holder("foreign")] {
            let refused = reg.end(
                &task.txn,
                &by,
                TxnState::Aborted,
                Some("legacy abort"),
                None,
                2_000,
            );
            assert_eq!(refused.unwrap_err(), TxnError::NotAuthor, "by {by:?}");
            assert_eq!(
                reg.task(&task.id).unwrap().state,
                TaskState::Running,
                "the task is untouched"
            );
            assert_eq!(
                reg.get(&task.txn).unwrap().state(),
                TxnState::Working,
                "the txn is untouched"
            );
        }
        let ended = reg
            .end_task(&task.id, &h, TaskState::Completed, Some("task.end"), 3_000)
            .unwrap();
        assert_eq!(ended.state, TaskState::Completed);
        assert_eq!(reg.get(&task.txn).unwrap().state(), TxnState::Committed);
    }

    /// H3: idle expiry names each task's actual bound, and skips paused, handed-over and
    /// in-flight tasks; defaults and bounds are the documented ones.
    #[test]
    fn idle_expiry_uses_the_tasks_own_bound_and_skips_protected_tasks() {
        let reg = reg();
        let h = Holder::install();
        let short = begin(
            &reg,
            &h,
            "five minute task",
            None,
            None,
            TaskOrigin::Auto,
            Some(TASK_IDLE_MIN_MS),
            1_000,
        )
        .unwrap()
        .task;
        let default = begin(
            &reg,
            &h,
            "default task",
            None,
            None,
            TaskOrigin::Auto,
            None,
            1_000,
        )
        .unwrap()
        .task;
        let capped = begin(
            &reg,
            &h,
            "max task",
            None,
            None,
            TaskOrigin::Auto,
            Some(TASK_IDLE_MAX_MS),
            1_000,
        )
        .unwrap()
        .task;
        // Bounds are clamped in the store (the capability also rejects out-of-range as -32602).
        let clamped = begin(
            &reg,
            &h,
            "clamped",
            None,
            None,
            TaskOrigin::Auto,
            Some(1),
            1_000,
        )
        .unwrap()
        .task;
        assert_eq!(short.idle_timeout_ms, TASK_IDLE_MIN_MS);
        assert_eq!(default.idle_timeout_ms, TASK_IDLE_TIMEOUT_MS);
        assert_eq!(capped.idle_timeout_ms, TASK_IDLE_MAX_MS);
        assert_eq!(clamped.idle_timeout_ms, TASK_IDLE_MIN_MS);

        let paused = begin(
            &reg,
            &h,
            "paused",
            None,
            None,
            TaskOrigin::Auto,
            None,
            1_000,
        )
        .unwrap()
        .task;
        set_paused(&reg, &paused.id, true);
        let handed = begin(
            &reg,
            &h,
            "handed",
            None,
            None,
            TaskOrigin::Auto,
            None,
            1_000,
        )
        .unwrap()
        .task;
        hand_over(&reg, &handed.id, &Holder::panel());
        let in_flight = begin(
            &reg,
            &h,
            "in flight",
            None,
            None,
            TaskOrigin::Auto,
            None,
            1_000,
        )
        .unwrap()
        .task;
        reg.task_call_started(&in_flight.txn);

        // At 5m+1s only the 5-minute task (and the clamped 5-minute one) is due; the paused,
        // handed-over and in-flight tasks are skipped even past the default bound.
        let first = reg.expire_idle_tasks(1_000 + TASK_IDLE_MIN_MS + 1);
        let first_ids: Vec<&str> = first.iter().map(|e| e.task.id.as_str()).collect();
        assert_eq!(first.len(), 2, "{first_ids:?}");
        assert!(first_ids.contains(&short.id.as_str()));
        assert!(first_ids.contains(&clamped.id.as_str()));
        for expiry in &first {
            assert_eq!(
                expiry.reason, "the task was idle for 5 minutes",
                "the reason names the task's own bound"
            );
            assert_eq!(expiry.task.reason.as_deref(), Some(expiry.reason.as_str()));
        }

        // Past 30m the default task expires; past 2h the max task expires; protected ones never.
        let second = reg.expire_idle_tasks(1_000 + TASK_IDLE_TIMEOUT_MS + 1);
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].task.id, default.id);
        assert_eq!(second[0].reason, "the task was idle for 30 minutes");
        let third = reg.expire_idle_tasks(1_000 + TASK_IDLE_MAX_MS + 1);
        assert_eq!(third.len(), 1);
        assert_eq!(third[0].task.id, capped.id);
        assert_eq!(third[0].reason, "the task was idle for 120 minutes");
        for protected in [&paused.id, &handed.id, &in_flight.id] {
            assert!(
                reg.task(protected).is_some(),
                "protected task {protected:?} is retained"
            );
        }
        assert_eq!(reg.task(&paused.id).unwrap().state, TaskState::Running);
        assert_eq!(reg.task(&handed.id).unwrap().state, TaskState::HandedOver);
        assert_eq!(reg.task(&in_flight.id).unwrap().state, TaskState::Running);
    }

    /// Capacity: the per-holder cap evicts only that holder's resting task; the global cap can
    /// evict another holder's resting auto task; only idle ≥5m, non-paused, non-in-flight tasks
    /// are candidates and a full board of fresh tasks answers `too_many_tasks`.
    #[test]
    fn capacity_evicts_preferring_resting_auto_tasks_and_refuses_when_none_is_evictable() {
        let reg = reg();
        let a = holder("holder-a");
        let b = holder("holder-b");
        // 8 tasks for A: the 9th under A evicts A's oldest idle task only.
        for i in 0..8 {
            begin(
                &reg,
                &a,
                &format!("a-{i}"),
                None,
                None,
                TaskOrigin::Auto,
                Some(10 * 60_000),
                1_000 + i,
            )
            .unwrap();
        }
        assert_eq!(reg.tasks().len(), 8);
        let ninth = begin(
            &reg,
            &a,
            "a-8",
            None,
            None,
            TaskOrigin::Auto,
            Some(10 * 60_000),
            1_000 + 60 * 60_000,
        )
        .unwrap();
        assert_eq!(
            ninth.evicted.len(),
            1,
            "the per-holder cap evicted one own task"
        );
        assert_eq!(ninth.evicted[0].title, "a-0");
        assert_eq!(ninth.task.state, TaskState::Running);
        let evicted = reg
            .task(&TaskId::parse(&evicted_id(&ninth.evicted[0])).unwrap())
            .expect("evicted task retained");
        assert_eq!(evicted.state, TaskState::Expired);
        assert_eq!(evicted.reason.as_deref(), Some(TASK_CAPACITY_REASON));
        assert_eq!(evicted.ended_by, None);

        // Fill the global board to 20: A holds 8, B gets 8, C gets 4.
        let c = holder("holder-c");
        for i in 0..8 {
            begin(
                &reg,
                &b,
                &format!("b-{i}"),
                None,
                None,
                TaskOrigin::Auto,
                Some(10 * 60_000),
                2_000 + i,
            )
            .unwrap();
        }
        for i in 0..4 {
            begin(
                &reg,
                &c,
                &format!("c-{i}"),
                None,
                None,
                TaskOrigin::Auto,
                Some(10 * 60_000),
                3_000 + i,
            )
            .unwrap();
        }
        assert_eq!(
            reg.tasks().iter().filter(|t| !t.state.is_ended()).count(),
            20
        );
        // A fresh task by B at a time where everyone is idle ≥5m: global cap evicts the oldest
        // resting auto task (any holder) and the new task is never the candidate.
        // C is under its own cap, so only the global cap applies: the oldest resting auto task
        // across holders (A's a-1) is evicted.
        let fresh = begin(
            &reg,
            &c,
            "c-new",
            None,
            None,
            TaskOrigin::Auto,
            Some(10 * 60_000),
            1_000 + 60 * 60_000,
        )
        .unwrap();
        assert_eq!(fresh.evicted.len(), 1);
        assert_eq!(
            fresh.evicted[0].title, "a-1",
            "oldest resting task was evicted"
        );
        assert_eq!(
            reg.tasks()
                .iter()
                .filter(|t| t.state == TaskState::Running)
                .count(),
            20
        );

        // A board of 20 fresh tasks (none idle 5m) refuses the 21st with too_many_tasks.
        let reg = TxnRegistry::new("capacity-fresh");
        let holders: Vec<Holder> = (0..3).map(|i| holder(&format!("fresh-{i}"))).collect();
        let mut count = 0;
        let now = 100_000;
        for h in &holders {
            while count < 20 && reg.list_tasks(h, None).len() < 8 {
                begin(&reg, h, "fresh", None, None, TaskOrigin::Auto, None, now).unwrap();
                count += 1;
            }
        }
        assert_eq!(count, 20);
        let refused = begin(
            &reg,
            &holders[0],
            "one too many",
            None,
            None,
            TaskOrigin::Auto,
            None,
            now + 1,
        )
        .unwrap_err();
        assert_eq!(
            refused,
            TaskError::TooMany {
                max_open: summrise_core::MAX_OPEN_TXNS,
                per_holder: summrise_core::task::MAX_OPEN_TASKS_PER_HOLDER
            }
        );
    }

    fn evicted_id(task: &Task) -> String {
        task.id.as_str().to_owned()
    }

    /// Session attribution: the per-task cap answers `too_many_sessions`, a session already bound
    /// to another task is never re-attributed, and a handed-over task accepts no new session.
    #[test]
    fn attaching_sessions_enforces_the_cap_ownership_and_no_cross_task_rebinding() {
        let reg = reg();
        let h = Holder::install();
        let task = begin(
            &reg,
            &h,
            "Sessions",
            None,
            None,
            TaskOrigin::Api,
            None,
            1_000,
        )
        .unwrap()
        .task;
        let other = begin(&reg, &h, "Other", None, None, TaskOrigin::Api, None, 1_000)
            .unwrap()
            .task;
        for i in 0..MAX_TASK_SESSIONS {
            reg.attach_session(
                &task.id,
                &SessionRef::new(format!("pty-{i}")),
                "terminal",
                "terminal.create",
                &h,
                1_000 + i as i64,
            )
            .unwrap_or_else(|error| panic!("session {i} attaches: {error:?}"));
        }
        assert_eq!(
            reg.attach_session(
                &task.id,
                &SessionRef::new("pty-over"),
                "terminal",
                "terminal.create",
                &h,
                2_000,
            )
            .unwrap_err(),
            TaskError::TooManySessions {
                max: MAX_TASK_SESSIONS
            }
        );
        // Idempotent same-task attach is fine.
        reg.attach_session(
            &task.id,
            &SessionRef::new("pty-0"),
            "terminal",
            "terminal.create",
            &h,
            2_001,
        )
        .unwrap();
        // A session already bound to `task` cannot be re-attributed to `other`.
        assert_eq!(
            reg.attach_session(
                &other.id,
                &SessionRef::new("pty-0"),
                "terminal",
                "terminal.create",
                &h,
                2_002,
            )
            .unwrap_err(),
            TaskError::NotOwned
        );
        assert_eq!(reg.task(&other.id).unwrap().sessions.len(), 0);
        // A foreign holder cannot attach to my task.
        assert_eq!(
            reg.attach_session(
                &task.id,
                &SessionRef::new("pty-foreign"),
                "terminal",
                "terminal.create",
                &holder("foreign"),
                2_003,
            )
            .unwrap_err(),
            TaskError::NotOwned
        );
        // Closing marks the record closed and keeps it in the task's session map.
        let (closed_task, entry) = reg
            .close_task_session(&SessionRef::new("pty-0"))
            .expect("the bound session closes");
        assert_eq!(closed_task, task.id);
        assert_eq!(entry.state, "closed");
        assert_eq!(
            reg.task(&task.id).unwrap().sessions["pty-0"].state,
            "closed"
        );
        // Closing an already-closed session record is a no-op, not a second event.
        assert!(
            reg.close_task_session(&SessionRef::new("pty-0")).is_none(),
            "an already-closed task session answers no fresh close"
        );
        // Handed over: the former AI holder is refused new sessions (`task_handed_over`), while the
        // effective holder (the operator who took over) may continue and attach its own sessions.
        // Use a fresh task: the cap test above already filled the task's session slots.
        let handed = begin(
            &reg,
            &h,
            "Handed over",
            None,
            None,
            TaskOrigin::Api,
            None,
            2_000,
        )
        .unwrap()
        .task;
        hand_over(&reg, &handed.id, &Holder::panel());
        assert_eq!(
            reg.attach_session(
                &handed.id,
                &SessionRef::new("pty-after-handover"),
                "terminal",
                "terminal.create",
                &h,
                3_000,
            )
            .unwrap_err(),
            TaskError::HandedOver
        );
        assert_eq!(
            reg.attach_session(
                &handed.id,
                &SessionRef::new("pty-panel"),
                "terminal",
                "terminal.create",
                &Holder::panel(),
                3_001,
            ),
            Ok(())
        );
        assert_eq!(
            reg.task(&handed.id).unwrap().sessions["pty-panel"].state,
            "open"
        );
    }

    #[test]
    fn full_auto_task_retires_without_a_holder_current_binding_and_guards_other_states() {
        let reg = reg();
        let h = Holder::install();
        let auto = begin(
            &reg,
            &h,
            "Full auto",
            None,
            None,
            TaskOrigin::Auto,
            None,
            1_000,
        )
        .unwrap()
        .task;
        for i in 0..MAX_TASK_SESSIONS {
            reg.attach_session(
                &auto.id,
                &SessionRef::new(format!("auto-session-{i}")),
                "terminal",
                "terminal.create",
                &h,
                1_000 + i as i64,
            )
            .expect("the auto task accepts sessions up to the cap");
        }
        // A stateful `/mcp` connection binds its current task on the session handle, not in the
        // registry holder-current slot: retirement still has to work for that task.
        reg.clear_holder_current(&h, &auto.id);
        assert_eq!(reg.holder_current(&h), None);
        let retired = reg
            .retire_full_auto_task(&auto.id, &h, "the automatic task reached its limit", 2_000)
            .expect("a full auto task retires");
        assert_eq!(retired.state, TaskState::Expired);
        assert_eq!(
            retired.reason.as_deref(),
            Some("the automatic task reached its limit")
        );
        assert!(retired.ended_by.is_none());
        assert_eq!(retired.sessions.len(), MAX_TASK_SESSIONS);
        assert!(
            reg.retire_full_auto_task(&auto.id, &h, "again", 2_001)
                .is_none(),
            "an already-retired task retires nothing"
        );

        // An explicit task at the same cap never auto-retires.
        let explicit = begin(
            &reg,
            &h,
            "Explicit full",
            None,
            None,
            TaskOrigin::Api,
            None,
            3_000,
        )
        .unwrap()
        .task;
        for i in 0..MAX_TASK_SESSIONS {
            reg.attach_session(
                &explicit.id,
                &SessionRef::new(format!("explicit-session-{i}")),
                "terminal",
                "terminal.create",
                &h,
                3_000 + i as i64,
            )
            .expect("the explicit task accepts sessions up to the cap");
        }
        assert!(reg
            .retire_full_auto_task(&explicit.id, &h, "limit", 4_000)
            .is_none());
        assert_eq!(
            reg.task(&explicit.id).expect("explicit task").state,
            TaskState::Running
        );

        // A full auto task with a call in flight stays put until that call finishes.
        let busy = begin(
            &reg,
            &h,
            "Busy auto",
            None,
            None,
            TaskOrigin::Auto,
            None,
            5_000,
        )
        .unwrap()
        .task;
        for i in 0..MAX_TASK_SESSIONS {
            reg.attach_session(
                &busy.id,
                &SessionRef::new(format!("busy-session-{i}")),
                "terminal",
                "terminal.create",
                &h,
                5_000 + i as i64,
            )
            .expect("the busy auto task accepts sessions up to the cap");
        }
        reg.task_call_started(&busy.txn);
        assert!(
            reg.retire_full_auto_task(&busy.id, &h, "limit", 6_000)
                .is_none(),
            "an in-flight auto task is not retired under the running call"
        );
        reg.task_call_finished(&busy.txn);
        assert_eq!(
            reg.retire_full_auto_task(&busy.id, &h, "limit", 6_001)
                .expect("the quiet full auto task retires")
                .state,
            TaskState::Expired
        );
    }
}

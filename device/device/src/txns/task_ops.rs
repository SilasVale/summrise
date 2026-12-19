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
    parse_plan_input, validate_key, validate_title, ClientAttribution, Plan, TaskId, TaskOrigin,
    TaskState, TaskTextError, MAX_RETAINED_TASKS, MAX_TASK_SESSIONS,
};
use summrise_core::{Holder, SessionRef, Txn, TxnError, TxnId, TxnState};

use super::registry::Inner;
use super::task::{
    idle_timeout_or_default, list_limit, task_bounds, Task, TaskBegin, TaskError, TaskExpiry,
    TaskSession, TASK_CAPACITY_REASON,
};
use super::TxnRegistry;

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
            if let Some(existing_id) = inner.task_keys.get(&lookup).cloned() {
                if let Some(existing) = inner.tasks.get(&existing_id) {
                    if existing.title == title && existing.plan == plan {
                        if existing.is_running() {
                            if let Some(task) = inner.tasks.get_mut(&existing_id) {
                                task.last_activity_ms = task.last_activity_ms.max(at_ms);
                            }
                        }
                        let task = inner
                            .tasks
                            .get(&existing_id)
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
            key: key.clone(),
        };
        inner.txns.insert(txn_id.clone(), txn);
        inner.last_used.insert(txn_id, at_ms);
        inner.tasks.insert(task_id.clone(), task.clone());
        if let Some(key) = key {
            inner.task_keys.insert((by.clone(), key), task_id);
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
            .end_record(&task.txn, by, txn_state, reason, None, at_ms)
            .map_err(|error| match error {
                TxnError::Unknown => TaskError::Unknown,
                TxnError::Ended => TaskError::Ended { state: task.state },
                _ => TaskError::NotOwned,
            })?;
        if let Some(task) = inner.tasks.get_mut(id) {
            task.reason = reason.map(str::to_owned);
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
        check_task_owner(&task, by)?;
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

    /// End running tasks whose idle bound has elapsed (paused and `handed_over` are skipped), and
    /// return them for the reaper's audit rows and `task.expired` events.
    ///
    /// The task's working transaction is aborted with `reason`, its state becomes `expired`, its
    /// session bindings stay readable for `task_ended` refusals, and it joins the retention
    /// window.
    pub(crate) fn expire_idle_tasks(&self, now_ms: i64, reason: &'static str) -> Vec<TaskExpiry> {
        let mut inner = self.lock();
        let idle: Vec<TaskId> = inner
            .tasks
            .values()
            .filter(|task| {
                task.state == TaskState::Running
                    && !task.paused
                    && task.in_flight == 0
                    && task.idle_expires_at_ms() <= now_ms
            })
            .map(|task| task.id.clone())
            .collect();
        let mut expired = Vec::new();
        for id in idle {
            let Some(task) = inner.tasks.get(&id).cloned() else {
                continue;
            };
            if inner
                .end_record(
                    &task.txn,
                    &Holder::panel(),
                    TxnState::Aborted,
                    Some(reason),
                    None,
                    now_ms,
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
                task.reason = Some(reason.to_owned());
            }
            if let Some(task) = inner.tasks.get(&id) {
                expired.push(TaskExpiry {
                    task: task.clone(),
                    txn: task.txn.clone(),
                    reason,
                });
            }
        }
        expired
    }
}

/// The ownership rule shared by every task operation and the call gate: the caller must be the
/// task's effective holder. Ended tasks answer `task_ended` first; a handed-over task answers
/// `task_paused` to a former owner and `task_not_owned` to anyone else.
pub(crate) fn check_task_owner(task: &Task, by: &Holder) -> Result<(), TaskError> {
    if task.state.is_ended() {
        return Err(TaskError::Ended { state: task.state });
    }
    if task.effective_holder() != by {
        if task.state == TaskState::HandedOver {
            return Err(TaskError::Paused {
                state: TaskState::HandedOver,
                retryable: false,
            });
        }
        return Err(TaskError::NotOwned);
    }
    Ok(())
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
            self.task_keys.retain(|_, task| task != &oldest);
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

/// Normalize a raw plan value for the task operations (the capability parses with `parse_plan_input`).
pub(crate) fn plan_from_value(value: &serde_json::Value) -> Result<Option<Plan>, TaskTextError> {
    parse_plan_input(value)
}

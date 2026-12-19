//! The record's ending and the registry's cleanup: the idle reaper, the session
//! abort, and the end that frees the slot, joins the retention window and answers a receipt.
//!
//! Split from `txns.rs` by cluster.

use summrise_core::task::TaskState;
use summrise_core::{Goal, Holder, SessionRef, Txn, TxnError, TxnId, TxnState, MAX_RETAINED_TXNS};

use super::registry::{Inner, TxnRegistry};
use super::Receipt;

impl TxnRegistry {
    /// Abort working records whose last admitted activity is at or before `cutoff_ms`.
    ///
    /// Cleanup is an Owner action by the panel door. The registry lock covers selection and ending,
    /// never audit or other I/O; callers receive receipts to audit after this method returns.
    pub(crate) fn expire_idle(&self, cutoff_ms: i64, now_ms: i64, reason: &str) -> Vec<Receipt> {
        let mut inner = self.lock();
        let idle: Vec<TxnId> = inner
            .txns
            .iter()
            // Task transactions are owned by the task expiry path: `expire_idle_tasks` ends the
            // task and its transaction together, so this legacy leg never orphans a task.
            .filter(|(_, txn)| txn.is_working() && !txn.is_task_scope())
            .filter_map(|(id, _)| {
                inner
                    .last_used
                    .get(id)
                    .filter(|last_used| **last_used <= cutoff_ms)
                    .map(|_| id.clone())
            })
            .collect();
        idle.into_iter()
            .map(|id| {
                inner
                    .end_record(
                        &id,
                        &Holder::panel(),
                        TxnState::Aborted,
                        Some(reason),
                        None,
                        now_ms,
                        false,
                    )
                    .expect("a selected working record is aborted by the panel owner")
            })
            .collect()
    }

    /// Abort only the working transaction bound to `session`, if it still has one.
    ///
    /// The session slot and ending are resolved under one registry guard, so concurrent callers
    /// cannot end the same record twice. No terminal lock or audit I/O is taken here.
    #[allow(dead_code)] // Task 3's terminal close/sweep calls this cleanup primitive.
    pub(crate) fn abort_session(
        &self,
        session: &SessionRef,
        reason: &str,
        now_ms: i64,
    ) -> Option<Receipt> {
        let mut inner = self.lock();
        let id = inner
            .sessions
            .get(session)
            .filter(|id| inner.txns.get(*id).is_some_and(Txn::is_working))
            .cloned()?;
        inner
            .end_record(
                &id,
                &Holder::panel(),
                TxnState::Aborted,
                Some(reason),
                None,
                now_ms,
                false,
            )
            .ok()
    }

    /// One transaction by id, ended ones included (the retention window answers a receipt).
    pub(crate) fn get(&self, id: &TxnId) -> Option<Txn> {
        self.lock().txns.get(id).cloned()
    }

    /// End a transaction as committed or aborted, and answer its receipt.
    ///
    /// The author rule, the state and the reason are checked before anything changes, so a refused
    /// ending leaves the record exactly as it was. The slot frees, the ending joins the retention
    /// window, and the oldest retired record is evicted past [`MAX_RETAINED_TXNS`].
    pub(crate) fn end(
        &self,
        id: &TxnId,
        by: &Holder,
        state: TxnState,
        reason: Option<&str>,
        goal_now: Option<Goal>,
        at_ms: i64,
    ) -> Result<Receipt, TxnError> {
        self.lock()
            .end_record(id, by, state, reason, goal_now, at_ms, false)
    }
}

impl Inner {
    pub(super) fn end_record(
        &mut self,
        id: &TxnId,
        by: &Holder,
        state: TxnState,
        reason: Option<&str>,
        goal_now: Option<Goal>,
        at_ms: i64,
        from_task: bool,
    ) -> Result<Receipt, TxnError> {
        debug_assert!(state.is_ended(), "an ending is committed or aborted");
        let Some(existing) = self.txns.get(id) else {
            return Err(TxnError::Unknown);
        };
        // D6/D11: a transaction that backs a Task is ended only through the Task layer
        // (`task.end`, idle expiry, capacity eviction). A legacy `txn.commit`/`txn.abort` (or any
        // other non-task end path) is refused before anything mutates: the task, its txn and its
        // holder-current binding stay exactly as they were.
        if existing.task().is_some() && !from_task {
            return Err(TxnError::NotAuthor);
        }
        // The receipt's "goal at end" is only present when the goal changed. `Some(None)` is a
        // clear: the field is present and null, which is the claim that it is gone.
        let changed = goal_now.as_ref() != existing.goal_at_start();
        let goal_at_end = changed.then_some(goal_now);
        {
            let txn = self
                .txns
                .get_mut(id)
                .expect("the record was just read under the same lock");
            match (state, txn.task().is_some()) {
                // Task endings were authorized by the Task layer (`check_task_owner`): the
                // effective holder may end a handed-over task even when it is not the legacy
                // author, and `task.end` is the only caller-provided ending for a task.
                (TxnState::Committed, true) => txn.commit_task(at_ms)?,
                (TxnState::Aborted, true) => txn.abort_task(reason, at_ms)?,
                (TxnState::Committed, false) => txn.commit(by, at_ms)?,
                (TxnState::Aborted, false) => txn.abort(by, reason, at_ms)?,
                (TxnState::Working, _) => unreachable!("an ending is committed or aborted"),
            }
        }
        let ended = self
            .txns
            .get(id)
            .cloned()
            .expect("the ending kept the record");
        self.sessions.retain(|_, open| open != id);
        self.devices.retain(|_, open| open != id);
        // A refused end reaches none of these mutations, including the private origin tag.
        self.panel.remove(id);
        self.last_used.remove(id);
        self.ended.push_back(id.clone());
        while self.ended.len() > MAX_RETAINED_TXNS {
            if let Some(oldest) = self.ended.pop_front() {
                self.txns.remove(&oldest);
            }
        }
        // One task = one working transaction: the Task-authorized ending paths (`task.end`,
        // idle expiry, capacity eviction) keep the task record in step. Legacy paths never
        // reach here for a task transaction (refused above), so no task state changes silently.
        if from_task {
            if let Some(task_id) = ended.task() {
                let task_state = match state {
                    TxnState::Committed => TaskState::Completed,
                    TxnState::Aborted => TaskState::Aborted,
                    TxnState::Working => unreachable!("an ending is committed or aborted"),
                };
                let task_id = task_id.clone();
                self.mark_task_ended(&task_id, task_state, Some(by), ended.reason(), at_ms);
            }
        }
        Ok(Receipt::of(&ended, goal_at_end))
    }
}

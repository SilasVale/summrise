//! Working-record reads and the observation counters: what the registry answers
//! about open transactions, and the counters a dispatched call advances.
//!
//! Split from `txns.rs` by cluster.

use summrise_core::txn::WorkSessionId;
use summrise_core::{Holder, HolderKind, SessionRef, Txn, TxnId};

use super::registry::{Inner, TxnRegistry};
use super::task::Task;

impl TxnRegistry {
    /// The working session-bound transaction of `session`, if it has one.
    pub(crate) fn working_on(&self, session: &SessionRef) -> Option<TxnId> {
        let inner = self.lock();
        inner
            .sessions
            .get(session)
            .filter(|id| inner.txns.get(*id).is_some_and(Txn::is_working))
            .cloned()
    }

    /// The working device-scope transaction this work session names, if it has one.
    ///
    /// Only a working record answers: an ended work session is selectable history, not an open
    /// slot. A session-bound transaction carries no work id and can never be resolved here.
    #[allow(dead_code)] // the panel's "End work session" dispatch consumes this next
    pub(crate) fn working_on_work(&self, work: &WorkSessionId) -> Option<TxnId> {
        let inner = self.lock();
        inner
            .txns
            .values()
            .find(|txn| {
                txn.is_working() && txn.is_device_scope() && txn.work_session() == Some(work)
            })
            .map(|txn| txn.id().clone())
    }

    /// The working device-scope transaction of `by`, if it has one (`install` never does).
    pub(crate) fn working_device_scope(&self, by: &Holder) -> Option<TxnId> {
        if by.kind == HolderKind::Install {
            return None;
        }
        let inner = self.lock();
        inner
            .devices
            .get(by)
            .filter(|id| inner.txns.get(*id).is_some_and(Txn::is_working))
            .cloned()
    }

    /// Record admitted activity without changing the transaction's observation counters.
    ///
    /// The device clock can move backwards and concurrent calls can finish out of order, so the
    /// newest timestamp wins. An ended or evicted record cannot gain activity again.
    pub(crate) fn touch(&self, id: &TxnId, at_ms: i64) {
        let mut inner = self.lock();
        if !inner.txns.get(id).is_some_and(Txn::is_working) {
            return;
        }
        let task_id = inner.txns.get(id).and_then(|txn| txn.task().cloned());
        let last_used = inner.last_used.entry(id.clone()).or_insert(at_ms);
        *last_used = (*last_used).max(at_ms);
        if let Some(task_id) = task_id {
            if let Some(task) = inner.tasks.get_mut(&task_id) {
                task.last_activity_ms = task.last_activity_ms.max(at_ms);
            }
        }
    }

    /// Every working record, independent of whether its begin row remains in the audit tail.
    pub(crate) fn working(&self) -> Vec<Txn> {
        self.lock()
            .txns
            .values()
            .filter(|txn| txn.is_working())
            .cloned()
            .collect()
    }

    /// Count one admitted call under `id`. A record that ended cannot gain observations.
    pub(crate) fn record_call(&self, id: &TxnId) {
        self.observe(id, |txn| txn.record_call(), |task| task.calls += 1);
    }

    /// Count one admitted call whose dispatch returned an error.
    pub(crate) fn record_failure(&self, id: &TxnId) {
        self.observe(id, |txn| txn.record_failure(), |task| task.failures += 1);
    }

    /// Count one call denied before dispatch with `id` resolved.
    pub(crate) fn record_refusal(&self, id: &TxnId) {
        self.observe(id, |txn| txn.record_refusal(), |task| task.refusals += 1);
    }

    /// Apply the same observation to the transaction and, when it belongs to one, its task:
    /// one call, one counter in both records.
    fn observe(
        &self,
        id: &TxnId,
        count_txn: impl FnOnce(&mut Txn),
        count_task: impl FnOnce(&mut Task),
    ) {
        let mut inner = self.lock();
        let Inner { txns, tasks, .. } = &mut *inner;
        let task_id = match txns.get_mut(id) {
            Some(txn) if txn.is_working() => {
                count_txn(txn);
                txn.task().cloned()
            }
            _ => return,
        };
        if let Some(task_id) = task_id {
            if let Some(task) = tasks.get_mut(&task_id) {
                count_task(task);
            }
        }
    }

    /// How many transactions are working, for production health and the backstop's own assertion.
    pub(crate) fn working_count(&self) -> usize {
        self.lock()
            .txns
            .values()
            .filter(|txn| txn.is_working())
            .count()
    }

    /// How many ended transactions are retained, for the eviction test.
    #[cfg(test)]
    pub(crate) fn retained_count(&self) -> usize {
        self.lock().ended.len()
    }
}

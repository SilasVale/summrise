//! One transaction: what the caller declared, and what the device observed under it.
//!
//! Split from `txn.rs` by cluster.

use crate::session::{Goal, Holder};
use crate::task::TaskId;

use super::{
    bounded_text, bounded_work_session, may_end, SessionRef, TxnError, TxnId, TxnState,
    WorkSessionId, TXN_PURPOSE_MAX_CHARS, TXN_REASON_MAX_CHARS,
};

/// One transaction: what the caller declared, and what the device observed under it.
///
/// The fields are private and the only writers are [`Txn::open`], the three `record_*` counters,
/// [`Txn::commit`] and [`Txn::abort`]. Nothing is *assignable*: the state moves only through an
/// ending, the reason is set only by an abort, and the counters only count what the device observed.
/// That is the contract's "a claim is never rewritten" enforced by the type rather than by
/// convention — a caller that wants a different purpose begins a different transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Txn {
    id: TxnId,
    purpose: String,
    pub(super) by: Holder,
    session: Option<SessionRef>,
    work_session: Option<WorkSessionId>,
    state: TxnState,
    reason: Option<String>,
    started_at_ms: i64,
    ended_at_ms: Option<i64>,
    goal_at_start: Option<Goal>,
    /// The task this working transaction belongs to, when it was opened for one.
    task: Option<TaskId>,
    calls: u64,
    failures: u64,
    refusals: u64,
}

impl Txn {
    /// Begin a transaction, or say why its purpose cannot be one.
    pub fn open(
        id: TxnId,
        purpose: &str,
        by: Holder,
        session: Option<SessionRef>,
        at_ms: i64,
        goal_at_start: Option<Goal>,
        work_session: Option<WorkSessionId>,
    ) -> Result<Txn, TxnError> {
        let purpose = bounded_text(purpose, TXN_PURPOSE_MAX_CHARS)?;
        if let Some(work) = &work_session {
            // Absence is `None`: an empty id would name no work while looking like a name.
            bounded_work_session(work)?;
        }
        Ok(Txn {
            id,
            purpose: purpose.to_owned(),
            by,
            session,
            work_session,
            state: TxnState::Working,
            reason: None,
            started_at_ms: at_ms,
            ended_at_ms: None,
            goal_at_start,
            task: None,
            calls: 0,
            failures: 0,
            refusals: 0,
        })
    }

    /// The id the device minted.
    pub fn id(&self) -> &TxnId {
        &self.id
    }

    /// Why this series of operations exists — the caller's sentence, trimmed and bounded.
    pub fn purpose(&self) -> &str {
        &self.purpose
    }

    /// Who declared it. Only this holder (or an Owner door) may end it.
    pub fn by(&self) -> &Holder {
        &self.by
    }

    /// `Some` when the transaction acts on a session; `None` when it acts on the machine.
    pub fn session(&self) -> Option<&SessionRef> {
        self.session.as_ref()
    }

    /// `Some` when the transaction is device-scope work with a stable identity; `None` for a
    /// session-bound transaction and for a manual panel control with no transaction.
    pub fn work_session(&self) -> Option<&WorkSessionId> {
        self.work_session.as_ref()
    }

    /// The task this transaction is the working record of, when it belongs to one.
    pub fn task(&self) -> Option<&TaskId> {
        self.task.as_ref()
    }

    /// Attach a task to a fresh transaction. The registry calls this only while minting the one
    /// working record a task owns; an existing record never changes its task.
    pub fn with_task(mut self, task: TaskId) -> Txn {
        self.task = Some(task);
        self
    }

    /// Whether this transaction is a task's working record (never device-scope work).
    pub fn is_task_scope(&self) -> bool {
        self.task.is_some()
    }

    /// Where it is: `Working` until an author ends it.
    pub fn state(&self) -> TxnState {
        self.state
    }

    /// The abort reason, when one was given.
    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }

    /// When it began, on the device's clock.
    pub fn started_at_ms(&self) -> i64 {
        self.started_at_ms
    }

    /// When it ended, if it has.
    pub fn ended_at_ms(&self) -> Option<i64> {
        self.ended_at_ms
    }

    /// The session's goal when the transaction began, if the session had one: the umbrella the work
    /// ran under, snapshotted at the start rather than read at the end.
    pub fn goal_at_start(&self) -> Option<&Goal> {
        self.goal_at_start.as_ref()
    }

    /// Calls admitted under this transaction, as the device observed them.
    pub fn calls(&self) -> u64 {
        self.calls
    }

    /// Admitted calls whose dispatch returned an error.
    pub fn failures(&self) -> u64 {
        self.failures
    }

    /// Calls denied before dispatch with this transaction resolved.
    pub fn refusals(&self) -> u64 {
        self.refusals
    }

    /// Whether this transaction acts on the machine rather than on a session or a task.
    pub fn is_device_scope(&self) -> bool {
        self.session.is_none() && self.task.is_none()
    }

    /// Whether it is still open.
    pub fn is_working(&self) -> bool {
        self.state == TxnState::Working
    }

    /// Whether this transaction may carry a call that names `session`.
    ///
    /// The two scopes never mix, and a session-bound transaction carries only its own session's
    /// calls. `Ok(())` is the gate's permission to resolve this transaction for the call; the
    /// refusal names which rule said no, so the client can act on it.
    pub fn admits(&self, session: Option<&SessionRef>) -> Result<(), TxnError> {
        match (self.session.as_ref(), session) {
            (Some(own), Some(named)) if own == named => Ok(()),
            (Some(_), Some(_)) => Err(TxnError::SessionMismatch),
            (None, None) => Ok(()),
            _ => Err(TxnError::ScopeMismatch),
        }
    }

    /// Count one admitted call. The device observes; the caller does not report.
    pub fn record_call(&mut self) {
        self.calls += 1;
    }

    /// Count one admitted call whose dispatch returned an error.
    pub fn record_failure(&mut self) {
        self.failures += 1;
    }

    /// Count one call denied before dispatch, with this transaction resolved.
    pub fn record_refusal(&mut self) {
        self.refusals += 1;
    }

    /// End it as committed: the caller's declaration, not a fact about the work.
    pub fn commit(&mut self, by: &Holder, at_ms: i64) -> Result<(), TxnError> {
        self.end(by, TxnState::Committed, None, at_ms)
    }

    /// End it as aborted, with the reason it did not achieve its purpose. Reverts nothing.
    pub fn abort(&mut self, by: &Holder, reason: Option<&str>, at_ms: i64) -> Result<(), TxnError> {
        self.end(by, TxnState::Aborted, reason, at_ms)
    }

    /// End a task's working transaction as committed, after the Task layer checked the task's
    /// effective-holder rule. The legacy author rule (`may_end`) is deliberately not consulted
    /// here: a handed-over task may be ended by its new effective holder even when that holder is
    /// not the transaction's original author, and legacy `txn.commit`/`txn.abort` never ends a
    /// task (the call layer refuses them). State and reason bounds are still enforced.
    pub fn commit_task(&mut self, at_ms: i64) -> Result<(), TxnError> {
        self.end_task(TxnState::Committed, None, at_ms)
    }

    /// End a task's working transaction as aborted with a reason, after the Task layer checked
    /// the task's effective-holder rule (see [`Txn::commit_task`]).
    pub fn abort_task(&mut self, reason: Option<&str>, at_ms: i64) -> Result<(), TxnError> {
        self.end_task(TxnState::Aborted, reason, at_ms)
    }

    /// The task-owned ending: state and reason validated, author rule left to the Task layer.
    fn end_task(
        &mut self,
        state: TxnState,
        reason: Option<&str>,
        at_ms: i64,
    ) -> Result<(), TxnError> {
        debug_assert!(state.is_ended(), "a commit or abort is an ending");
        if self.state.is_ended() {
            return Err(TxnError::Ended);
        }
        let reason = match reason {
            Some(text) => Some(bounded_text(text, TXN_REASON_MAX_CHARS)?.to_owned()),
            None => None,
        };
        self.state = state;
        self.reason = reason;
        self.ended_at_ms = Some(at_ms);
        Ok(())
    }

    /// The one ending path: the author rule, then the state, then the reason — each checked before
    /// anything is written, so a refused end leaves the record exactly as it was.
    fn end(
        &mut self,
        by: &Holder,
        state: TxnState,
        reason: Option<&str>,
        at_ms: i64,
    ) -> Result<(), TxnError> {
        debug_assert!(state.is_ended(), "a commit or abort is an ending");
        if self.state.is_ended() {
            return Err(TxnError::Ended);
        }
        if !may_end(self, by) {
            return Err(TxnError::NotAuthor);
        }
        let reason = match reason {
            Some(text) => Some(bounded_text(text, TXN_REASON_MAX_CHARS)?.to_owned()),
            None => None,
        };
        self.state = state;
        self.reason = reason;
        self.ended_at_ms = Some(at_ms);
        Ok(())
    }
}

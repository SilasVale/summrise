//! Admission and begin: the one place an id is minted, a slot is claimed and a
//! goal is written, under one registry guard.
//!
//! Split from `txns.rs` by cluster. `lock` and `begin_locked` are `pub(super)` because
//! the registry's remaining operations still call them.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use summrise_core::txn::WorkSessionId;
use summrise_core::{
    may_begin, Goal, Holder, HolderKind, SessionRef, Txn, TxnError, TxnId, MAX_OPEN_TXNS,
};

use super::registry::{BeginError, Inner, TxnRegistry};

impl TxnRegistry {
    #[allow(dead_code)]
    pub(crate) fn new(boot: impl Into<String>) -> TxnRegistry {
        TxnRegistry::with_device(boot, "")
    }

    /// A registry whose task ids carry the device's wire id (the first 16 hex characters).
    pub(crate) fn with_device(boot: impl Into<String>, device_wire_id: &str) -> TxnRegistry {
        let boot = boot.into();
        TxnRegistry {
            device_prefix: summrise_core::task::device_prefix(device_wire_id),
            boot,
            inner: Mutex::new(Inner::default()),
            next_id: AtomicU64::new(1),
            next_task: AtomicU64::new(1),
        }
    }

    /// The 16-hex device prefix task ids carry; the records and loops capabilities use the same
    /// machine id so every id on this device joins.
    pub(crate) fn device_prefix(&self) -> &str {
        &self.device_prefix
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// An advisory admission check; it reserves nothing after this call returns.
    ///
    /// Callers that write a session goal must use [`Self::begin_with_goal`] for the final check and
    /// write. This preflight alone cannot protect a goal from a concurrent slot/capacity refusal.
    pub(crate) fn check_begin(
        &self,
        by: &Holder,
        session: Option<&SessionRef>,
    ) -> Result<(), TxnError> {
        self.lock().check(by, session)
    }

    /// Begin a transaction, or say why its slot is taken or its text is not one line.
    ///
    /// `goal_at_start` is the session's goal at this moment (after a begin that writes one), and
    /// `at_ms` is the device's clock. The id is minted here; a refused begin mints nothing.
    #[cfg(test)]
    pub(crate) fn begin(
        &self,
        by: Holder,
        purpose: &str,
        session: Option<SessionRef>,
        goal_at_start: Option<Goal>,
        at_ms: i64,
    ) -> Result<Txn, TxnError> {
        match self.begin_with_goal(by, purpose, session, at_ms, || {
            Ok::<_, std::convert::Infallible>(goal_at_start)
        }) {
            Ok(txn) => Ok(txn),
            Err(BeginError::Txn(error)) => Err(error),
            Err(BeginError::Goal(never)) => match never {},
        }
    }

    /// Admit, obtain the goal, and publish its record under one registry guard.
    ///
    /// `goal` may synchronously update/snapshot terminal metadata only after admission and purpose
    /// validation succeed. A failed goal operation must leave its metadata unchanged. It must not
    /// reenter this registry, await, publish events, or perform I/O: the nested lock order is this
    /// registry → terminal sessions, whose private guard never calls back into this registry.
    /// No id/slot is reserved until all fallible operations have succeeded, so refusal needs no
    /// rollback and cannot overwrite a goal another legitimate writer published in the meantime.
    pub(crate) fn begin_with_goal<E>(
        &self,
        by: Holder,
        purpose: &str,
        session: Option<SessionRef>,
        at_ms: i64,
        goal: impl FnOnce() -> Result<Option<Goal>, E>,
    ) -> Result<Txn, BeginError<E>> {
        let mut inner = self.lock();
        self.begin_locked(&mut inner, by, purpose, session, at_ms, goal)
    }

    pub(super) fn begin_locked<E>(
        &self,
        inner: &mut Inner,
        by: Holder,
        purpose: &str,
        session: Option<SessionRef>,
        at_ms: i64,
        goal: impl FnOnce() -> Result<Option<Goal>, E>,
    ) -> Result<Txn, BeginError<E>> {
        inner
            .check(&by, session.as_ref())
            .map_err(BeginError::Txn)?;
        // The value type owns validation. Probe before the goal operation or id mint, so no later
        // text refusal can leave a goal behind or consume an id.
        Txn::open(
            TxnId::new("txn-probe"),
            purpose,
            by.clone(),
            None,
            0,
            None,
            None,
        )
        .map_err(BeginError::Txn)?;
        let goal_at_start = goal().map_err(BeginError::Goal)?;
        // The transaction id and the work id share one counter value, so a work session names
        // exactly the begin that minted it. A session-bound begin has its terminal session as its
        // only attribution and mints no work id.
        let seq = self.next_id.fetch_add(1, Ordering::Relaxed);
        let id = TxnId::new(format!("txn-{}-{}", self.boot, seq));
        let work_session = session
            .is_none()
            .then(|| WorkSessionId::new(format!("work-{}-{}", self.boot, seq)));
        let txn = Txn::open(
            id.clone(),
            purpose,
            by.clone(),
            session.clone(),
            at_ms,
            goal_at_start,
            work_session,
        )
        .expect("the same purpose was validated before the goal operation");
        inner.txns.insert(id.clone(), txn.clone());
        inner.last_used.insert(id.clone(), at_ms);
        match session {
            Some(session) => {
                inner.sessions.insert(session, id);
            }
            None => {
                // `install` is the direct `/mcp` door, and every direct client is the same holder:
                // a slot would make the second client's begin `txn_already_open`. It is absent, so
                // a direct client always names its transaction explicitly.
                if by.kind != HolderKind::Install {
                    inner.devices.insert(by, id);
                }
            }
        }
        Ok(txn)
    }
}

impl Inner {
    /// The slot and backstop rules, decided before an id is minted or a goal is written.
    fn check(&self, by: &Holder, session: Option<&SessionRef>) -> Result<(), TxnError> {
        // **A CLIENT'S WORK IS SESSION-BOUND.** A token, a grant or a mesh peer may not open a
        // device-scope transaction: the machine's own surfaces (the console's operator, the panel
        // and the install door) are the ones that act on the machine without a session. This is the
        // one point both `begin` and `check_begin` pass through, and no other call mints a record.
        if session.is_none() && by.kind.is_client_credential() {
            return Err(TxnError::SessionRequired);
        }
        let slot = match session {
            Some(session) => self.sessions.get(session).and_then(|id| self.txns.get(id)),
            None if by.kind == HolderKind::Install => None,
            None => self.devices.get(by).and_then(|id| self.txns.get(id)),
        };
        may_begin(slot)?;
        if self.txns.values().filter(|txn| txn.is_working()).count() >= MAX_OPEN_TXNS {
            return Err(TxnError::TooManyOpen);
        }
        Ok(())
    }
}

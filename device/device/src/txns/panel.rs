//! Panel units: the implicit transactions the console's panel reserves per request,
//! and the participant count that decides when one ends.
//!
//! Split from `txns.rs` by cluster.

use summrise_core::{Holder, SessionRef, Txn, TxnId, TxnState};

use crate::capabilities::terminal::{PtyRegistry, SessionId};

use super::goal::{goal_now, registered_goal};
use super::registry::{BeginError, PanelAdmissionError, PanelParticipants, PanelTxn, TxnRegistry};
use super::Receipt;

impl TxnRegistry {
    /// Resolve or create a panel unit and reserve its participant in the same scope lock.
    /// Only owned terminal metadata is read here; no guard crosses audit or capability awaits.
    pub(crate) fn admit_panel(
        &self,
        terminal: &PtyRegistry,
        session: &SessionId,
        at_ms: i64,
    ) -> Result<PanelTxn, PanelAdmissionError> {
        let mut inner = self.lock();
        let goal = registered_goal(terminal, session).ok_or(PanelAdmissionError::SessionMissing)?;
        let scope = SessionRef::new(session.as_str());
        if let Some(id) = inner.sessions.get(&scope).cloned() {
            if inner.txns.get(&id).is_some_and(Txn::is_working) {
                let owned = if let Some(participants) = inner.panel.get_mut(&id) {
                    participants.active += 1;
                    true
                } else {
                    false
                };
                return Ok(PanelTxn { id, owned });
            }
        }
        let opened = match self.begin_locked(
            &mut inner,
            Holder::panel(),
            &format!("your panel on {}", session.as_str()),
            Some(scope),
            at_ms,
            || Ok::<_, std::convert::Infallible>(goal),
        ) {
            Ok(opened) => opened,
            Err(BeginError::Txn(error)) => return Err(PanelAdmissionError::Txn(error)),
            Err(BeginError::Goal(never)) => match never {},
        };
        let id = opened.id().clone();
        inner.panel.insert(
            id.clone(),
            PanelParticipants {
                active: 1,
                reason: None,
            },
        );
        Ok(PanelTxn { id, owned: true })
    }

    /// Release one implicit participant. Zero participants and the ending are one atomic move.
    /// An explicit owner's successful end clears the tag immediately; later releases are no-ops.
    pub(crate) fn finish_panel(
        &self,
        terminal: &PtyRegistry,
        id: &TxnId,
        owned: bool,
        reason: Option<&'static str>,
        at_ms: i64,
    ) -> Option<Receipt> {
        if !owned {
            return None;
        }
        let mut inner = self.lock();
        let participants = inner.panel.get_mut(id)?;
        debug_assert!(
            participants.active > 0,
            "a reserved participant is consumed once"
        );
        participants.active -= 1;
        participants.reason = participants.reason.or(reason);
        if participants.active != 0 {
            return None;
        }
        let reason = participants.reason;
        // `goal_now` uses the already-locked record and the terminal's owned snapshot. It never
        // reenters this registry. The established nesting remains registry -> sessions -> output.
        let goal = goal_now(
            terminal,
            inner.txns.get(id).expect("a tagged unit owns its record"),
        );
        let state = if reason.is_some() {
            TxnState::Aborted
        } else {
            TxnState::Committed
        };
        Some(
            inner
                .end_record(id, &Holder::panel(), state, reason, goal, at_ms, false)
                .expect(
                    "a working auto unit ends by its own author with a bounded internal reason",
                ),
        )
    }
}

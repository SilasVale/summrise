//! The declared unit of work (design §2.2): a transaction groups the calls of one intention.
//!
//! A transaction is a **record**, not an atomic operation. `commit` and `abort` are the caller's
//! declarations; they revert nothing. The state is exactly `Working | Committed | Aborted` — there
//! is no declared-outcome enum, because a caller that says "failed" would be declaring a fact it
//! does not own. What happened is the device's observation ([`Txn::calls`], [`Txn::failures`],
//! [`Txn::refusals`]), and the receipt puts that beside the declaration.
//!
//! **Scope.** A transaction is *session-bound* when it acts on a session (`Some(SessionRef)`) and
//! *device-scope* when it acts on the machine (`None`). The two never mix ([`Txn::admits`]): a
//! machine call may not ride a session's transaction, and a session call may not ride the machine's
//! ([`TxnError::ScopeMismatch`]). There is no cross-session transaction — a session-bound
//! transaction carries only its own session's calls ([`TxnError::SessionMismatch`]).
//!
//! **Bounds.** [`MAX_OPEN_TXNS`] is a *chosen* backstop, not a derived count: the per-session and
//! per-caller slots are what bound live work, and the device-wide cap keeps a flood of distinct
//! holders from growing the registry without limit. [`MAX_RETAINED_TXNS`] is what the device keeps
//! of the ended ones. The collections that count to those caps live with the registry that holds
//! the transactions; this module owns the values and the rules that answer them.

use std::fmt;

use crate::session::{Goal, Holder, HolderKind};

mod record;
pub use self::record::Txn;

mod limits;
pub use self::limits::{
    MAX_OPEN_TXNS, MAX_RETAINED_TXNS, TXN_PURPOSE_MAX_CHARS, TXN_REASON_MAX_CHARS,
};

mod state;
pub use self::state::TxnState;

mod error;
pub use self::error::TxnError;

mod ids;
pub use self::ids::{SessionRef, TxnId, WorkSessionId};

/// Whether a begin may have its slot.
///
/// `slot` is the working transaction already occupying it: the named session's working transaction
/// for a session-bound begin, or the caller's own working device-scope transaction for a
/// device-scope one. One working transaction per slot, so a second begin is
/// [`TxnError::AlreadyOpen`] — it never replaces the open one, because that record's author and
/// counters are facts. A slot holding an ended record is not an occupant: the device moves the id
/// out of the slot when it ends, and this accepts the move if it is asked early.
pub fn may_begin(slot: Option<&Txn>) -> Result<(), TxnError> {
    match slot {
        Some(txn) if txn.is_working() => Err(TxnError::AlreadyOpen),
        _ => Ok(()),
    }
}

/// Only the transaction's author, or an Owner door (`install`, `panel`), may end it.
///
/// An Owner door may end anyone's transaction because it is the device's own operator (the direct
/// `/mcp` door is `install`); no other holder may, so a client token cannot close another client's
/// work, and the counters cannot be rewritten by someone who did not declare the transaction.
pub fn may_end(txn: &Txn, by: &Holder) -> bool {
    txn.by == *by || matches!(by.kind, HolderKind::Install | HolderKind::Panel)
}

/// The text a transaction may carry: trimmed, one line, 1..=`cap` characters.
///
/// [`TxnError::TooManyText`] is the only text refusal this vocabulary has (the error set is the
/// contract's), so an empty or multi-line purpose or reason is refused with it too: a purpose that
/// is not one line is not a smaller purpose, it is not a purpose. `txn.begin`'s declaration refuses
/// the same shapes as `arguments` before this runs; this is what the value itself guarantees.
fn bounded_text(text: &str, cap: usize) -> Result<&str, TxnError> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > cap || text.chars().any(char::is_control) {
        return Err(TxnError::TooManyText);
    }
    Ok(text)
}

/// A work session id must actually name work: an empty value is not a hidden `None`.
fn bounded_work_session(id: &WorkSessionId) -> Result<(), TxnError> {
    if id.as_str().is_empty() {
        return Err(TxnError::TooManyText);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{Goal, Holder, HolderKind};

    fn holder(kind: HolderKind, token_id: Option<&str>) -> Holder {
        Holder {
            kind,
            token_id: token_id.map(str::to_owned),
        }
    }

    fn session(id: &str) -> SessionRef {
        SessionRef::new(id)
    }

    fn open(id: &str, by: Holder, on: Option<SessionRef>, at_ms: i64) -> Txn {
        Txn::open(
            TxnId::new(id),
            "verify the suite",
            by,
            on,
            at_ms,
            None,
            None,
        )
        .expect("a purpose is one line")
    }

    #[test]
    fn a_device_scope_transaction_carries_its_work_session_id() {
        let by = holder(HolderKind::Panel, None);
        let work = WorkSessionId::new("work-bee001-1");
        let txn = Txn::open(
            TxnId::new("txn-bee001-1"),
            "review the workspace",
            by,
            None,
            10,
            None,
            Some(work.clone()),
        )
        .expect("a purpose is one line");

        assert!(txn.is_device_scope());
        assert_eq!(txn.work_session(), Some(&work));
        assert_eq!(
            txn.work_session().map(WorkSessionId::as_str),
            Some("work-bee001-1")
        );
        assert_eq!(work.to_string(), "work-bee001-1");

        let bound = Txn::open(
            TxnId::new("txn-bee001-2"),
            "work in a terminal",
            holder(HolderKind::Token, Some("srm_a")),
            Some(session("session-1")),
            11,
            None,
            None,
        )
        .expect("a purpose is one line");
        assert_eq!(
            bound.work_session(),
            None,
            "a session-bound transaction carries no work session id"
        );
    }

    #[test]
    fn an_empty_work_session_id_is_not_a_work_session() {
        assert_eq!(
            Txn::open(
                TxnId::new("txn-bee001-1"),
                "review the workspace",
                holder(HolderKind::Panel, None),
                None,
                10,
                None,
                Some(WorkSessionId::new("  ")),
            ),
            Err(TxnError::TooManyText),
            "absence is None, never an empty work session id"
        );
    }

    #[test]
    fn a_session_refusal_names_the_fix() {
        // The refusal is the whole rule a client reads: who must work inside a session, and the two
        // calls that make one. A sentence that stops at "session required" leaves the client stuck.
        //
        // The sentence names the one call this build accepts: `txn.begin {session}` binds to a live
        // **terminal** session (`capabilities/txn.rs::live_session`), so offering a browser page
        // would send a client to `unknown_session`. The wording is pinned, not merely checked for
        // two substrings.
        assert_eq!(
            TxnError::SessionRequired.to_string(),
            "a client must work inside a session: create one with `terminal.create`, then \
             `txn.begin {session, purpose}`"
        );
    }

    #[test]
    fn two_direct_clients_each_begin_and_use_their_own_device_scope_transaction() {
        // Both direct clients arrive through the same door (`install`), so the holder alone cannot
        // tell them apart: each names its own transaction id, and the id is what every row and
        // every receipt carries. Two of them are two records, never one shared slot.
        let install = holder(HolderKind::Install, None);
        let mut a = open("txn-1", install.clone(), None, 10);
        let mut b = open("txn-2", install.clone(), None, 11);

        assert_eq!((a.id().as_str(), b.id().as_str()), ("txn-1", "txn-2"));
        for txn in [&a, &b] {
            assert_eq!(
                txn.state(),
                TxnState::Working,
                "a begin is open until it ends"
            );
            assert!(
                txn.is_device_scope(),
                "a begin with no session acts on the machine"
            );
        }

        a.record_call();
        a.record_call();
        b.record_call();
        assert_eq!(
            (a.calls(), b.calls()),
            (2, 1),
            "each transaction observes its own calls"
        );

        // Ending one ends only its own record: the other client's transaction is still working.
        a.commit(&install, 20).expect("its author may end it");
        assert_eq!(
            (a.id().as_str(), a.state(), a.calls()),
            ("txn-1", TxnState::Committed, 2),
            "the committed record is its own receipt"
        );
        assert_eq!((b.state(), b.calls()), (TxnState::Working, 1));
    }

    #[test]
    fn a_transaction_is_session_scoped_or_device_scope_and_never_both() {
        let install = holder(HolderKind::Install, None);
        let on_first = open("txn-1", install.clone(), Some(session("session-1")), 10);
        let on_second = open("txn-2", install.clone(), Some(session("session-2")), 11);
        let on_machine = open("txn-3", install, None, 12);

        assert_eq!(
            on_first.session().map(SessionRef::as_str),
            Some("session-1")
        );
        assert!(on_machine.is_device_scope());

        // A session-bound transaction carries its own session's calls...
        assert_eq!(on_first.admits(Some(&session("session-1"))), Ok(()));
        // ...and no other session's: the session is bigger than the transaction.
        assert_eq!(
            on_first.admits(Some(&session("session-2"))),
            Err(TxnError::SessionMismatch)
        );
        assert_eq!(
            on_first.admits(on_second.session()),
            Err(TxnError::SessionMismatch)
        );

        // The scopes never mix, in either direction.
        assert_eq!(on_first.admits(None), Err(TxnError::ScopeMismatch));
        assert_eq!(
            on_machine.admits(Some(&session("session-1"))),
            Err(TxnError::ScopeMismatch)
        );
        assert_eq!(on_machine.admits(None), Ok(()));
    }

    #[test]
    fn one_device_scope_transaction_per_caller() {
        let by = holder(HolderKind::Token, Some("srm_a"));
        let mut first = open("txn-1", by.clone(), None, 10);
        first.record_call();

        assert_eq!(may_begin(None), Ok(()), "an empty slot takes a begin");
        assert_eq!(
            may_begin(Some(&first)),
            Err(TxnError::AlreadyOpen),
            "the caller's working device-scope transaction occupies the slot"
        );

        // Never replaced: the open record's author and counters are facts.
        assert_eq!(first.state(), TxnState::Working);
        assert_eq!(first.calls(), 1);
        assert_eq!(*first.by(), by);

        // The slot frees when it ends, and an ended record is not an occupant.
        first.commit(&by, 20).expect("its author may end it");
        assert_eq!(may_begin(Some(&first)), Ok(()));
    }

    #[test]
    fn a_transaction_is_open_until_its_author_ends_it() {
        let by = holder(HolderKind::Console, Some("operator"));
        let mut txn = open("txn-1", by.clone(), Some(session("session-1")), 10);

        assert_eq!(
            (txn.state(), txn.ended_at_ms(), txn.reason()),
            (TxnState::Working, None, None)
        );
        assert!(may_end(&txn, &by), "the author ends it");
        assert!(
            may_end(&txn, &holder(HolderKind::Install, None)),
            "the install door is an Owner door"
        );
        assert!(
            may_end(&txn, &holder(HolderKind::Panel, None)),
            "the panel is an Owner door"
        );
        for other in [
            holder(HolderKind::Console, Some("operator-2")),
            holder(HolderKind::Token, Some("srm_a")),
            holder(HolderKind::Grant, None),
            holder(HolderKind::Mesh, None),
        ] {
            assert!(!may_end(&txn, &other), "{:?} may not end it", other.kind);
        }

        // A refused end leaves the record exactly as it was.
        assert_eq!(
            txn.commit(&holder(HolderKind::Token, Some("srm_a")), 20),
            Err(TxnError::NotAuthor)
        );
        assert_eq!(txn.state(), TxnState::Working);
        assert_eq!(txn.ended_at_ms(), None);

        assert_eq!(txn.commit(&by, 20), Ok(()));
        assert_eq!(
            (txn.state(), txn.ended_at_ms()),
            (TxnState::Committed, Some(20))
        );
        assert_eq!(txn.commit(&by, 21), Err(TxnError::Ended));
        assert_eq!(
            txn.abort(&by, Some("too late"), 22),
            Err(TxnError::Ended),
            "an ended transaction cannot end twice"
        );
        assert_eq!(
            (txn.state(), txn.ended_at_ms()),
            (TxnState::Committed, Some(20)),
            "a refused end rewrites nothing"
        );
    }

    #[test]
    fn the_bounds_are_values() {
        // The two caps are chosen, not derived: the backstop bounds live work device-wide, the
        // retention bounds the history the page can show. The live set is smaller than the
        // retention, or a full device could fill its history with its own working set.
        assert_eq!(MAX_OPEN_TXNS, 20, "the device-wide backstop is a chosen 20");
        assert_eq!(
            MAX_RETAINED_TXNS, 64,
            "the 64 newest ended transactions are kept"
        );
        assert_eq!(TXN_PURPOSE_MAX_CHARS, 200);
        assert_eq!(TXN_REASON_MAX_CHARS, 200);
        const {
            assert!(
                MAX_OPEN_TXNS < MAX_RETAINED_TXNS,
                "the working set is smaller than the retained history"
            );
        };

        // The caps are enforced at the value, not only declared.
        let by = holder(HolderKind::Install, None);
        let at_cap = "x".repeat(TXN_PURPOSE_MAX_CHARS);
        assert!(
            Txn::open(
                TxnId::new("txn-1"),
                &at_cap,
                by.clone(),
                None,
                10,
                None,
                None
            )
            .is_ok(),
            "{TXN_PURPOSE_MAX_CHARS} characters is a purpose"
        );
        let over = "x".repeat(TXN_PURPOSE_MAX_CHARS + 1);
        assert_eq!(
            Txn::open(TxnId::new("txn-1"), &over, by.clone(), None, 10, None, None),
            Err(TxnError::TooManyText)
        );
        for text in ["", "  ", "two\nlines"] {
            assert_eq!(
                Txn::open(TxnId::new("txn-1"), text, by.clone(), None, 10, None, None),
                Err(TxnError::TooManyText),
                "{text:?} is not one line of a purpose"
            );
        }

        let mut txn = open("txn-1", by.clone(), None, 10);
        let reason_over = "x".repeat(TXN_REASON_MAX_CHARS + 1);
        assert_eq!(
            txn.abort(&by, Some(&reason_over), 20),
            Err(TxnError::TooManyText)
        );
        assert_eq!(
            (txn.state(), txn.ended_at_ms()),
            (TxnState::Working, None),
            "a refused abort leaves the transaction working"
        );
    }

    #[test]
    fn an_aborted_transaction_keeps_its_calls() {
        let by = holder(HolderKind::Token, Some("srm_a"));
        let mut txn = open("txn-1", by.clone(), Some(session("session-1")), 10);
        txn.record_call();
        txn.record_call();
        txn.record_failure();
        txn.record_refusal();
        let observed = (txn.calls(), txn.failures(), txn.refusals());

        assert_eq!(txn.abort(&by, Some("the build was red"), 30), Ok(()));
        assert_eq!(txn.state(), TxnState::Aborted);
        assert_eq!(txn.reason(), Some("the build was red"));
        assert_eq!(txn.ended_at_ms(), Some(30));
        assert_eq!(
            (txn.calls(), txn.failures(), txn.refusals()),
            observed,
            "an abort reverts nothing: the observed calls stay the record"
        );
    }

    #[test]
    fn a_goal_is_snapshotted_at_the_start() {
        let author = holder(HolderKind::Console, Some("operator"));
        let goal = Goal::new("ship the spine", author, 5).expect("one sentence");
        let txn = Txn::open(
            TxnId::new("txn-1"),
            "verify the suite",
            holder(HolderKind::Token, Some("srm_a")),
            Some(session("session-1")),
            10,
            Some(goal.clone()),
            None,
        )
        .expect("a purpose is one line");
        assert_eq!(txn.goal_at_start(), Some(&goal));
    }
}

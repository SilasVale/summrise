//! The transaction record: scope, endings, counters and the goal snapshot.

use super::*;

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
             `txn.begin {session, purpose}` and pass `txn` on the calls that name no session; if \
             the machine restarted, its sessions and transactions were reset — create a new \
             session and transaction"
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

//! Idle expiry, session abort and the working-record reads.

use super::*;

#[test]
fn working_on_work_session_resolves_only_working_device_scope_records() {
    let registry = TxnRegistry::new("bee001");
    let by = holder(HolderKind::Panel, None);
    let txn = begin(&registry, by.clone(), None).expect("a work session begins");
    let work = txn
        .work_session()
        .expect("a device-scope begin has a work session id")
        .clone();

    assert_eq!(registry.working_on_work(&work).as_ref(), Some(txn.id()));

    let bound = begin(
        &registry,
        holder(HolderKind::Token, Some("srm_a")),
        Some(session("session-1")),
    )
    .expect("a session-bound begin mints no work id");
    assert_eq!(bound.work_session(), None);
    assert_eq!(registry.working_on_work(&work).as_ref(), Some(txn.id()));

    registry
        .end(txn.id(), &by, TxnState::Committed, None, None, 20)
        .expect("its author may end it");
    assert_eq!(
        registry.working_on_work(&work),
        None,
        "an ended record is no longer a working work session"
    );
}

#[test]
fn recent_activity_prevents_idle_expiry() {
    let registry = TxnRegistry::new("test");
    let txn = registry
        .begin(
            Holder::install(),
            "long-running work",
            Some(session("session-1")),
            None,
            1,
        )
        .expect("a transaction begins");
    registry.touch(txn.id(), 86_399_999);

    let expired = registry.expire_idle(1, 86_400_000, "the transaction was idle for 24 hours");

    assert!(
        expired.is_empty(),
        "recent activity keeps the record working"
    );
    assert_eq!(
        registry.get(txn.id()).map(|record| record.state()),
        Some(TxnState::Working)
    );
}

#[test]
fn idle_working_records_are_aborted_and_slots_freed() {
    let registry = TxnRegistry::new("test");
    let by = Holder::install();
    let idle = begin(&registry, by.clone(), Some(session("idle-session")))
        .expect("the idle transaction begins");
    let ended = begin(&registry, by.clone(), Some(session("ended-session")))
        .expect("the ended transaction begins");
    registry
        .end(ended.id(), &by, TxnState::Committed, None, None, 2)
        .expect("its author commits it");

    let receipts = registry.expire_idle(
        86_400_000,
        86_400_001,
        "the transaction was idle for 24 hours",
    );

    assert_eq!(receipts.len(), 1, "only the idle working record is reaped");
    let receipt = &receipts[0];
    assert_eq!(receipt.txn, *idle.id());
    assert_eq!(receipt.state, TxnState::Aborted);
    assert_eq!(
        receipt.by, by,
        "the receipt keeps the declaration's author; the panel owner performed the end"
    );
    assert_eq!(
        receipt.reason.as_deref(),
        Some("the transaction was idle for 24 hours")
    );
    assert_eq!(receipt.ended_at_ms, 86_400_001);
    assert_eq!(registry.working_on(&session("idle-session")), None);
    assert_eq!(
        registry.get(ended.id()).map(|record| record.state()),
        Some(TxnState::Committed),
        "an ended record is not rewritten by an idle sweep"
    );
    begin(&registry, by, Some(session("idle-session")))
        .expect("the reap freed the session slot and global capacity");
}

#[test]
fn working_lists_every_working_record() {
    let registry = TxnRegistry::new("test");
    begin(&registry, Holder::install(), Some(session("session-1")))
        .expect("the session-bound record begins");
    begin(&registry, Holder::panel(), None).expect("the device-scope record begins");

    let mut ids: Vec<String> = registry
        .working()
        .into_iter()
        .map(|txn| txn.id().as_str().to_owned())
        .collect();
    ids.sort_unstable();

    assert_eq!(
        ids,
        vec!["txn-test-1".to_owned(), "txn-test-2".to_owned()],
        "the live registry, not a bounded audit tail, supplies every working record"
    );
    assert_eq!(registry.working_count(), 2);
}

#[test]
fn abort_session_ends_only_that_sessions_working_record() {
    let registry = TxnRegistry::new("test");
    let by = holder(HolderKind::Token, Some("srm_a"));
    let first =
        begin(&registry, by.clone(), Some(session("session-a"))).expect("the first session begins");
    let second = begin(&registry, by.clone(), Some(session("session-b")))
        .expect("the second session begins");

    let receipt = registry
        .abort_session(
            &session("session-a"),
            "the terminal session closed",
            86_400_001,
        )
        .expect("the session owns one working record");

    assert_eq!(receipt.txn, *first.id());
    assert_eq!(receipt.state, TxnState::Aborted);
    assert_eq!(
        receipt.by, by,
        "the receipt keeps the declaration's author; the panel owner performed the end"
    );
    assert_eq!(
        receipt.reason.as_deref(),
        Some("the terminal session closed")
    );
    assert_eq!(receipt.ended_at_ms, 86_400_001);
    assert_eq!(registry.working_on(&session("session-a")), None);
    assert_eq!(
        registry.working_on(&session("session-b")).as_ref(),
        Some(second.id()),
        "the other session's record is untouched"
    );
    assert!(
        registry
            .abort_session(
                &session("session-a"),
                "the terminal session closed",
                86_400_002,
            )
            .is_none(),
        "the ended session has no second record to abort"
    );
}

#[test]
fn an_ending_by_another_holder_leaves_the_record_working() {
    let registry = TxnRegistry::new("test");
    let author = holder(HolderKind::Token, Some("srm_a"));
    let txn = begin(&registry, author.clone(), Some(session("session-a")))
        .expect("a begin inside a session");
    assert_eq!(
        registry.end(
            txn.id(),
            &holder(HolderKind::Token, Some("srm_b")),
            TxnState::Committed,
            None,
            None,
            20,
        ),
        Err(TxnError::NotAuthor)
    );
    assert_eq!(
        registry.get(txn.id()).map(|record| record.state()),
        Some(TxnState::Working)
    );
}

//! Beginning a transaction: admission, id minting and the goal write.

use super::*;

#[test]
fn a_device_scope_begin_mints_a_work_session_id_from_the_same_counter() {
    let registry = TxnRegistry::new("bee001");
    let panel = holder(HolderKind::Panel, None);
    let first = begin(&registry, panel, None).expect("the panel begins device-scope work");
    let second = begin(&registry, Holder::install(), None).expect("a second device-scope begin");

    assert_eq!(first.id().as_str(), "txn-bee001-1");
    assert_eq!(second.id().as_str(), "txn-bee001-2");
    assert_eq!(
        first.work_session().map(WorkSessionId::as_str),
        Some("work-bee001-1")
    );
    assert_eq!(
        second.work_session().map(WorkSessionId::as_str),
        Some("work-bee001-2"),
        "two device-scope transactions have two distinct work sessions"
    );
    assert_ne!(first.work_session(), second.work_session());
}

#[test]
fn a_session_bound_begin_mints_no_work_session_id() {
    let registry = TxnRegistry::new("bee001");
    let by = holder(HolderKind::Token, Some("srm_a"));
    let txn = begin(&registry, by, Some(session("session-1"))).expect("a session-bound begin");

    assert_eq!(txn.id().as_str(), "txn-bee001-1");
    assert_eq!(txn.work_session(), None);
}

#[test]
fn a_refused_begin_mints_no_work_session_id_and_consumes_no_counter() {
    let registry = TxnRegistry::new("bee001");
    let refused = registry.begin_with_goal(
        Holder::install(),
        "two\nlines",
        None,
        1,
        || -> Result<Option<Goal>, ()> {
            panic!("an invalid purpose must not reach the goal operation")
        },
    );
    assert!(matches!(
        refused,
        Err(BeginError::Txn(TxnError::TooManyText))
    ));
    assert_eq!(registry.working_count(), 0);

    let accepted = begin(&registry, Holder::install(), None).expect("no id was consumed");
    assert_eq!(accepted.id().as_str(), "txn-bee001-1");
    assert_eq!(
        accepted.work_session().map(WorkSessionId::as_str),
        Some("work-bee001-1"),
        "the refusal minted no work session id"
    );
}

#[test]
fn an_invalid_purpose_never_runs_the_goal_operation_or_mints_an_id() {
    let registry = TxnRegistry::new("test");
    let refused = registry.begin_with_goal(
        Holder::install(),
        "two\nlines",
        None,
        1,
        || -> Result<Option<Goal>, ()> {
            panic!("an invalid purpose must not reach the goal operation")
        },
    );
    assert!(matches!(
        refused,
        Err(BeginError::Txn(TxnError::TooManyText))
    ));
    assert_eq!(registry.working_count(), 0);
    let accepted = begin(&registry, Holder::install(), None).expect("the refusal reserved no slot");
    assert_eq!(
        accepted.id().as_str(),
        "txn-test-1",
        "the refusal minted no id"
    );
}

#[test]
fn a_goal_failure_leaves_admission_available_without_minting_an_id() {
    let registry = TxnRegistry::new("test");
    let by = holder(HolderKind::Token, Some("srm_a"));
    let on = session("session-1");
    let refused = registry.begin_with_goal(by.clone(), "valid work", Some(on.clone()), 1, || {
        Err::<Option<Goal>, _>("goal refused")
    });
    assert!(matches!(refused, Err(BeginError::Goal("goal refused"))));
    assert_eq!(registry.working_count(), 0);
    assert_eq!(registry.working_on(&on), None);
    let accepted = begin(&registry, by, Some(on)).expect("the failed goal reserved no slot");
    assert_eq!(
        accepted.id().as_str(),
        "txn-test-1",
        "the goal failure minted no id"
    );
}

#[test]
fn a_client_cannot_begin_without_a_session_but_the_machine_surfaces_can() {
    // A token, a grant and a mesh peer are clients: their work is session-bound, so a begin
    // naming no session is refused and mints nothing. The console's operator, the panel and the
    // install door are the machine's own surfaces and keep device-scope transactions.
    let registry = TxnRegistry::new("test");
    for (kind, token_id) in [
        (HolderKind::Token, Some("srm_a")),
        (HolderKind::Grant, None),
        (HolderKind::Mesh, None),
    ] {
        assert_eq!(
            begin(&registry, holder(kind, token_id), None),
            Err(TxnError::SessionRequired),
            "{kind:?} may not begin outside a session"
        );
        assert_eq!(
            registry.working_count(),
            0,
            "{kind:?}: a refused begin mints nothing"
        );
    }
    for (kind, token_id) in [
        (HolderKind::Install, None),
        (HolderKind::Panel, None),
        (HolderKind::Console, Some("operator")),
    ] {
        let txn = begin(&registry, holder(kind, token_id), None)
            .unwrap_or_else(|error| panic!("{kind:?} keeps device-scope begins: {error}"));
        assert!(
            txn.is_device_scope(),
            "{kind:?} begins a transaction on the machine"
        );
    }
}

#[test]
fn a_second_begin_on_the_same_session_is_refused() {
    let registry = TxnRegistry::new("test");
    let by = holder(HolderKind::Token, Some("srm_a"));
    begin(&registry, by.clone(), Some(session("session-1"))).expect("the first begin");
    assert_eq!(
        begin(&registry, by.clone(), Some(session("session-1"))),
        Err(TxnError::AlreadyOpen)
    );
    // A different session is a different slot: the rule is per session, not per caller.
    begin(&registry, by.clone(), Some(session("session-2"))).expect("another session may begin");
}

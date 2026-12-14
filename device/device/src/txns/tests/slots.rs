//! The two scope slots, the open backstop and the retention window.

use super::*;

#[test]
fn two_direct_clients_each_begin_and_use_their_own_device_scope_transaction() {
    // Every direct `/mcp` client arrives as `install`, and `install` has no slot, so the second
    // client's begin is not `txn_already_open`: each names its own record. The slot rule that
    // protects a console or a token is not imposed on the door that has no credential id.
    let registry = TxnRegistry::new("test");
    let install = holder(HolderKind::Install, None);
    let first = begin(&registry, install.clone(), None).expect("the first client begins");
    let second = begin(&registry, install.clone(), None).expect("the second client begins");

    assert_ne!(first.id(), second.id(), "two begins are two records");
    assert_eq!(
        registry.working_device_scope(&install),
        None,
        "install has no device-scope slot to inherit from"
    );
    assert!(first.is_device_scope() && second.is_device_scope());

    registry.record_call(first.id());
    registry.record_call(second.id());
    registry.record_call(second.id());
    assert_eq!(
        (
            registry.get(first.id()).map(|txn| txn.calls()),
            registry.get(second.id()).map(|txn| txn.calls())
        ),
        (Some(1), Some(2)),
        "each record observes its own calls"
    );

    let receipt = registry
        .end(first.id(), &install, TxnState::Committed, None, None, 20)
        .expect("its author may end it");
    assert_eq!((receipt.calls, receipt.state), (1, TxnState::Committed));
    assert_eq!(
        registry.get(second.id()).map(|txn| txn.state()),
        Some(TxnState::Working),
        "ending one record ends only that record"
    );
}

#[test]
fn the_console_holds_one_device_scope_transaction_across_calls() {
    let registry = TxnRegistry::new("test");
    let console = holder(HolderKind::Console, Some("operator"));
    let first = begin(&registry, console.clone(), None).expect("the console begins one");
    assert_eq!(
        registry.working_device_scope(&console).as_ref(),
        Some(first.id()),
        "the console's working device-scope transaction occupies its slot"
    );
    assert_eq!(
        begin(&registry, console.clone(), None),
        Err(TxnError::AlreadyOpen),
        "a second begin is refused, never a replacement"
    );

    registry.record_call(first.id());
    let receipt = registry
        .end(first.id(), &console, TxnState::Committed, None, None, 30)
        .expect("its author ends it");
    assert_eq!(receipt.calls, 1, "the console's calls are on its receipt");
    assert_eq!(
        registry.working_device_scope(&console),
        None,
        "ending frees the slot"
    );
    let second = begin(&registry, console.clone(), None).expect("a new unit may begin");
    assert_ne!(first.id(), second.id());
}

#[test]
fn ending_frees_only_the_slot_it_occupied() {
    let registry = TxnRegistry::new("test");
    let by = holder(HolderKind::Grant, None);
    let first = begin(&registry, by.clone(), Some(session("session-1"))).expect("a begin");
    let second = begin(&registry, by.clone(), Some(session("session-2"))).expect("a begin");
    registry
        .end(
            first.id(),
            &by,
            TxnState::Aborted,
            Some("not this one"),
            None,
            20,
        )
        .expect("its author ends it");
    assert_eq!(registry.working_on(&session("session-1")), None);
    assert_eq!(
        registry.working_on(&session("session-2")).as_ref(),
        Some(second.id()),
        "the other session's record is untouched"
    );
}

#[test]
fn an_id_from_a_previous_boot_never_joins_a_new_transaction() {
    // The tail a restarted device still holds: a group from the previous boot, whose counter
    // also started at one.
    let tail = [
        serde_json::json!({
            "event": "begin", "id": 1, "tool": "txn.begin", "txn": "txn-1",
            "args": "purpose=before the restart",
        }),
        serde_json::json!({ "event": "end", "id": 1, "txn": "txn-1", "outcome": "started" }),
    ];
    let old: Vec<&str> = tail.iter().filter_map(|row| row["txn"].as_str()).collect();
    assert_eq!(old, vec!["txn-1", "txn-1"], "the old tail is one group");

    let registry = TxnRegistry::new("newb00t");
    let new = registry
        .begin(
            holder(HolderKind::Install, None),
            "after the restart",
            None,
            None,
            10,
        )
        .expect("a begin")
        .id()
        .as_str()
        .to_owned();

    assert_eq!(new, "txn-newb00t-1", "the boot scopes the id");
    assert!(
        !old.contains(&new.as_str()),
        "the new record cannot equal a row the old boot left behind"
    );
    let mut groups: Vec<&str> = old.clone();
    groups.push(new.as_str());
    groups.sort_unstable();
    groups.dedup();
    assert_eq!(
        groups.len(),
        2,
        "the old tail and the new record are two groups, not one merged group: {groups:?}"
    );
}

#[test]
fn the_twenty_first_open_transaction_is_refused_with_synthetic_refs() {
    // Twenty is the chosen device-wide backstop, and it is a cap on WORKING records: twenty
    // may be open, so it is the twenty-first begin that is refused. The holders are synthetic
    // because this test is about the collection's bound, not any credential's slot. The install
    // door begins them because it has no device-scope slot to fill: a client's begins are
    // session-bound (round 27), and each of those would need its own live session.
    let registry = TxnRegistry::new("test");
    for index in 0..MAX_OPEN_TXNS {
        begin(
            &registry,
            holder(HolderKind::Install, None),
            Some(session(&format!("session-{index}"))),
        )
        .unwrap_or_else(|error| panic!("begin {index} is admitted: {error}"));
    }
    assert_eq!(registry.working_count(), MAX_OPEN_TXNS);
    assert_eq!(
        begin(
            &registry,
            holder(HolderKind::Install, None),
            Some(session("session-one-too-many"))
        ),
        Err(TxnError::TooManyOpen),
        "a twenty-first working transaction is the backstop's refusal"
    );
    assert_eq!(
        registry.working_count(),
        MAX_OPEN_TXNS,
        "nothing was admitted"
    );
}

#[test]
fn the_65th_ended_transaction_evicts_the_oldest() {
    let registry = TxnRegistry::new("test");
    let by = holder(HolderKind::Install, None);
    let mut ids = Vec::new();
    for index in 0..=MAX_RETAINED_TXNS {
        let txn = begin(
            &registry,
            by.clone(),
            Some(session(&format!("session-{index}"))),
        )
        .expect("a synthetic session begins");
        ids.push(txn.id().clone());
        registry
            .end(txn.id(), &by, TxnState::Committed, None, None, 20)
            .expect("its author ends it");
    }
    assert_eq!(
        registry.retained_count(),
        MAX_RETAINED_TXNS,
        "the retention window is exactly the newest {MAX_RETAINED_TXNS}"
    );
    assert_eq!(
        registry.get(&ids[0]),
        None,
        "the oldest ended record was evicted"
    );
    assert!(
        registry.get(&ids[1]).is_some(),
        "the second-oldest is the window's oldest retained record"
    );
    assert!(registry.get(&ids[ids.len() - 1]).is_some());
}

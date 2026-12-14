//! The slot rules and the text bounds.

use super::*;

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

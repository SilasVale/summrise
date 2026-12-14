//! The bounds are values, not derived counts.

use super::*;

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

//! A failure the receipt does or does not hide, and what an ended entry says.

use super::*;

#[test]
fn a_committed_receipt_does_not_hide_a_failure() {
    let at = BOOT + 10_000;
    let mut txns = vec![txn("txn-1", "publish the release", None, "committed", at)];
    txns[0].calls = 5;
    txns[0].failures = 1;
    txns[0].refusals = 2;
    let html = page(&ledger(Vec::new(), txns, vec![], None)).into_string();

    assert!(
        html.contains(">committed<"),
        "the ending is the declared state: {html}"
    );
    assert!(
        html.contains("1 failure") && html.contains("2 refused"),
        "the receipt reports the device's failures and refusals: {html}"
    );
    assert!(
        !html.contains("No receipt yet"),
        "a committed transaction has a receipt: {html}"
    );
}

#[test]
fn a_committed_transaction_with_a_failure_says_so() {
    // The declared ending against the observed calls: the author committed, and one call
    // failed. The noun is the receipt's, singular at one.
    assert_eq!(
        drift(&reading("committed", 5, 1, 0)).as_deref(),
        Some("Committed over 1 failed call.")
    );
    assert_eq!(
        drift(&reading("committed", 5, 3, 0)).as_deref(),
        Some("Committed over 3 failed calls.")
    );

    let at = BOOT + 10_000;
    let mut txns = vec![txn("txn-1", "publish the release", None, "committed", at)];
    txns[0].calls = 5;
    txns[0].failures = 1;
    let html = page(&ledger(Vec::new(), txns, vec![], None)).into_string();
    let line = receipt_drift(&html).expect("a committed receipt over a failure draws the hint");
    assert!(
        line.contains(r#"<span class="receipt-drift-label">drift</span>"#),
        "the element carries the visible drift label: {line}"
    );
    assert!(
        line.contains("Committed over 1 failed call."),
        "the receipt's own sentence is drawn: {line}"
    );
}

#[test]
fn an_aborted_transaction_with_no_failure_says_the_ending_is_its_authors() {
    // An abort the record cannot justify: no call failed and none was refused, so the ending
    // is the author's decision, not something the device observed.
    assert_eq!(
        drift(&reading("aborted", 2, 0, 0)).as_deref(),
        Some("Aborted after 2 clean calls — the ending is the author's, not the record's.")
    );
    // The wire omits a counter that was zero; the receipt's u64s carry it explicitly, so a
    // receipt that retained only `calls: 2` is exactly this reading.
    assert_eq!(
        drift(&ReceiptReading {
            state: "aborted",
            calls: 2,
            failures: 0,
            refusals: 0,
            retained: true,
        })
        .as_deref(),
        Some("Aborted after 2 clean calls — the ending is the author's, not the record's.")
    );
    assert_eq!(
        drift(&reading("aborted", 1, 0, 0)).as_deref(),
        Some("Aborted after 1 clean call — the ending is the author's, not the record's.")
    );
    // An abort after a failure is consistent: the failure is the record's, and there is no
    // drift.
    assert_eq!(drift(&reading("aborted", 2, 1, 0)), None);

    // The rendered receipt, not only the rule: the page draws the same sentence.
    let at = BOOT + 10_000;
    let txns = vec![txn("txn-1", "stop before the release", None, "aborted", at)];
    let html = page(&ledger(Vec::new(), txns, vec![], None)).into_string();
    let line = receipt_drift(&html).expect("an abort over clean calls draws the hint");
    assert!(
        line.contains(
            "Aborted after 2 clean calls — the ending is the author's, not the record's."
        ),
        "the abort's own sentence is drawn: {line}"
    );
}

#[test]
fn an_empty_transaction_says_it_recorded_no_calls() {
    // A receipt that closed without observing a single call: whatever the purpose said, the
    // record holds no work to compare it with.
    assert_eq!(
        drift(&reading("committed", 0, 0, 0)).as_deref(),
        Some("Ended with no calls recorded.")
    );
    assert_eq!(
        drift(&reading("aborted", 0, 0, 0)).as_deref(),
        Some("Ended with no calls recorded.")
    );

    // The rendered receipt, not only the rule: an empty commit draws the same sentence.
    let at = BOOT + 10_000;
    let mut txns = vec![txn("txn-1", "an empty transaction", None, "committed", at)];
    txns[0].calls = 0;
    txns[0].duration_ms = 0;
    let html = page(&ledger(Vec::new(), txns, vec![], None)).into_string();
    let line = receipt_drift(&html).expect("an empty receipt draws the hint");
    assert!(
        line.contains("Ended with no calls recorded."),
        "the empty receipt's own sentence is drawn: {line}"
    );
}

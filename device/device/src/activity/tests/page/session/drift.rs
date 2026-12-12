//! The drift line: declared receipt against observed calls.

use super::*;

#[test]
fn a_clean_committed_transaction_has_no_drift_line() {
    // A clean commit is the normal ending; it earns no sentence at all.
    assert_eq!(drift(&reading("committed", 5, 0, 0)), None);
    // A working transaction has no declared ending to compare; an orphan has no receipt.
    assert_eq!(
        drift(&ReceiptReading {
            state: "working",
            calls: 2,
            failures: 0,
            refusals: 0,
            retained: true,
        }),
        None
    );
    assert_eq!(
        drift(&ReceiptReading {
            state: "committed",
            calls: 5,
            failures: 1,
            refusals: 0,
            retained: false,
        }),
        None
    );

    let at = BOOT + 10_000;
    let mut txns = vec![txn("txn-1", "verify the suite", None, "committed", at)];
    txns[0].calls = 5;
    let html = page(&ledger(Vec::new(), txns, vec![], None)).into_string();
    assert!(
        receipt_drift(&html).is_none(),
        "a clean receipt draws no hint: {html}"
    );
}

#[test]
fn the_drift_line_names_both_sides() {
    let sentence = drift(&reading("committed", 4, 2, 0)).expect("the line exists");
    assert_eq!(sentence, "Committed over 2 failed calls.");
    // The declaration (`Committed`) and the observation (`2 failed calls`) are both in the line.
    assert!(
        sentence.contains("Committed"),
        "the declared ending: {sentence}"
    );
    assert!(
        sentence.contains("2 failed calls"),
        "the observed calls: {sentence}"
    );
    // The receipt's total is not the drift: only the side that disagrees is counted.
    assert!(
        !sentence.contains("4 calls"),
        "the line does not repeat the total: {sentence}"
    );
    // Refusals are the same arithmetic, and the noun agrees with the receipt's count.
    assert_eq!(
        drift(&reading("committed", 4, 0, 2)).as_deref(),
        Some("Committed over 2 refused calls.")
    );
    assert_eq!(
        drift(&reading("committed", 4, 0, 1)).as_deref(),
        Some("Committed over 1 refused call.")
    );
}

#[test]
fn the_drift_line_invents_no_fact() {
    let at = BOOT + 10_000;
    let mut txns = vec![txn("txn-1", "fix the failing test", None, "committed", at)];
    txns[0].calls = 9;
    txns[0].failures = 1;
    txns[0].reason = Some("the build was red".to_owned());
    let html = page(&ledger(Vec::new(), txns, vec![], None)).into_string();
    let line = receipt_drift(&html).expect("the receipt draws its hint");
    let sentence = line
        .split_once("</span>")
        .map(|(_, rest)| rest.trim_end_matches("</p>").trim().to_owned())
        .expect("the drift element carries its label");
    // The sentence is the receipt's arithmetic and nothing else: not the purpose, not the
    // reason, not the total, not the duration.
    assert_eq!(sentence, "Committed over 1 failed call.");
    for claim in [
        "fix the failing test",
        "the build was red",
        "9 calls",
        "1m 0s",
    ] {
        assert!(
            !sentence.contains(claim),
            "the hint invents no fact from {claim}: {sentence}"
        );
    }
}

//! The receipt's evidence: its deep link and its grouping against the rows.

use super::*;

#[test]
fn receipt_deep_link_opens_the_named_evidence() {
    let facts = ledger(
        vec![],
        vec![txn(
            "txn-selected",
            "inspect receipt",
            Some("session-1"),
            "committed",
            BOOT,
        )],
        vec![session_facts("session-1", "you", true)],
        Some("txn-selected"),
    );
    let html = page(&facts).into_string();
    let entry = html
        .split_once(r#"data-txn="txn-selected""#)
        .unwrap()
        .1
        .split_once("</article>")
        .unwrap()
        .0;
    assert!(
        entry.contains(r#"<details class="work-evidence" open>"#),
        "the receipt deep link reveals its evidence"
    );
}

#[test]
fn profile_adapted_rows_leave_receipt_grouping_intact() {
    let at = BOOT + 1_000;
    let [begin, end] = denied_call(7, at, "browser.open", "denied", "txn-browser");
    let mut receipt = txn(
        "txn-browser",
        "inspect the bounded page",
        None,
        "committed",
        at,
    );
    receipt.calls = 1;
    receipt.refusals = 1;
    let facts = ledger(vec![begin, end], vec![receipt], Vec::new(), None);

    let record = crate::activity::ledger(&facts);
    assert_eq!(record.groups.len(), 1, "the call stays with its receipt");
    let group = &record.groups[0];
    assert!(group.retained);
    assert_eq!(group.state, "committed");
    assert_eq!(group.purpose, "inspect the bounded page");
    assert_eq!(group.steps.len(), 1);
    assert_eq!(group.steps[0].status, "failed");
    assert!(group.steps[0].refused);
    assert_eq!(group.window_calls, 1);
    assert_eq!(group.window_failures, 1);
    assert_eq!(group.window_refusals, 1);
}

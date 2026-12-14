//! The state word and what the entry says about the transaction's standing.

use super::*;

#[test]
fn the_panel_activity_ledger_offers_owner_abort_only_for_retained_working_transactions() {
    let at = BOOT + 10_000;
    let mut txns = vec![
        txn("txn-working", "recover this work", None, "working", at),
        txn(
            "txn-committed",
            "finished work",
            None,
            "committed",
            at + 10_000,
        ),
        txn("txn-aborted", "stopped work", None, "aborted", at + 20_000),
    ];
    let mut orphan = txn("txn-unretained", "old work", None, "working", at + 30_000);
    orphan.retained = false;
    txns.push(orphan);
    let facts = ledger(Vec::new(), txns, vec![], None);
    let html = page(&facts).into_string();

    let action = r#"action="/api/panel/txns/txn-working/abort""#;
    let start = html
        .find(action)
        .expect("the retained working entry offers abort");
    let form = &html[start..]
        .split_once("</form>")
        .expect("the abort form closes")
        .0;
    assert!(form.contains(&format!(
        r#"name="panel_token" value="{}""#,
        facts.panel_token
    )));
    assert!(
        form.contains(r#"class="txn-abort""#)
            && form.contains(r#"id="txn-abort-hint-txn-working""#)
            && form.contains(r#"aria-describedby="txn-abort-hint-txn-working""#),
        "the destructive form carries its danger surface and binds the consequence to the button: {form}"
    );
    assert_eq!(html.matches(r#"action="/api/panel/txns/"#).count(), 1);
    for id in ["txn-committed", "txn-aborted", "txn-unretained"] {
        assert!(
            !html.contains(&format!(r#"action="/api/panel/txns/{id}/abort""#)),
            "{id} must not offer abort: {html}"
        );
    }
}

/// The ledger's section label is not a run-on sentence and does not call finished work current:
/// the session and holder already stand in the goal meta, and the ending says which work it is.
#[test]
fn the_ledger_labels_the_transactions_without_calling_ended_work_current() {
    let at = BOOT + 10_000;
    for state in ["working", "committed", "aborted"] {
        let html = page(&ledger(
            Vec::new(),
            vec![txn("txn-1", "publish", Some("session-1"), state, at)],
            vec![session_facts("session-1", "the operator", true)],
            None,
        ))
        .into_string();
        assert!(
            html.contains(r#"<h2 class="ledger-group-head">Transactions</h2>"#),
            "{state}: the ledger is labelled at its own level: {html}"
        );
        assert!(
            !html.contains("Current work"),
            "{state}: a held record is not automatically current work: {html}"
        );
    }
}

#[test]
fn the_receipt_is_declared_then_observed() {
    let at = BOOT + 10_000;
    let mut txns = vec![txn("txn-1", "verify the suite", None, "committed", at)];
    txns[0].calls = 9;
    txns[0].failures = 1;
    txns[0].refusals = 2;
    let html = page(&ledger(Vec::new(), txns, vec![], None)).into_string();
    let start = html.find(r#"class="receipt""#).expect("the receipt exists");
    let close = html[start..].find("</div>").expect("the receipt closes") + start;
    let receipt = &html[start..close];

    let declared = receipt
        .find(r#"<span class="receipt-label">Declared</span>"#)
        .unwrap_or_else(|| panic!("the declaration is labelled: {receipt}"));
    let observed = receipt
        .find(r#"<span class="receipt-label">Observed</span>"#)
        .unwrap_or_else(|| panic!("the observation is labelled: {receipt}"));
    let drift = receipt
        .find(r#"<p class="receipt-drift">"#)
        .unwrap_or_else(|| panic!("the hint sits under the two parts: {receipt}"));
    assert!(
        declared < observed && observed < drift,
        "the receipt reads Declared, then Observed, then the hint: {receipt}"
    );
    assert!(
        receipt.contains(r#"<span class="receipt-big">Committed.</span>"#),
        "the declaration is the receipt's state word: {receipt}"
    );
    assert!(
        receipt.contains("9 calls")
            && receipt.contains("1 failure")
            && receipt.contains("2 refused"),
        "the observation is the receipt's own counts: {receipt}"
    );
    assert!(
        receipt.contains("Committed over 1 failed call."),
        "the hint compares the two parts: {receipt}"
    );
}

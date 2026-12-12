//! The receipt and the state word: what the entry's chip and evidence say.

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

//! The window counts the entry prints beside its summary.

use super::*;

/// A zero is not an alarm and a repeated number is not evidence: a clean working transaction's
/// Left block reads calm and the entry does not restate the summary counts, while a refused call
/// makes the window line appear (its numbers differ from the receipt's) and the failure count
/// keeps the error colour.
#[test]
fn counts_are_printed_at_one_scale_unless_the_window_differs() {
    let at = BOOT + 10_000;
    let mut clean = txn("txn-1", "fix the parser", Some("session-1"), "working", at);
    clean.calls = 1;
    let html = page(&ledger(
        vec![
            tagged_begin(
                11,
                at + 1_000,
                "terminal.run",
                Some("session=session-1"),
                "txn-1",
            ),
            tagged_end(11, at + 1_500, true, "txn-1"),
        ],
        vec![clean],
        vec![session_facts("session-1", "the operator", true)],
        None,
    ))
    .into_string();
    assert!(
        html.contains(r#"<p class="receipt-clear">No failures or refusals so far.</p>"#),
        "a clean working transaction reads calm: {html}"
    );
    assert!(
        !html.contains(r#"class="receipt-pending""#) && !html.contains("Observed in this window:"),
        "zero is not an alarm and the summary is not repeated: {html}"
    );

    let mut refused_facts = ledger(
        denied_call(11, at + 1_000, "terminal.run", "txn_required", "txn-1").to_vec(),
        vec![txn(
            "txn-1",
            "fix the parser",
            Some("session-1"),
            "working",
            at,
        )],
        vec![session_facts("session-1", "the operator", true)],
        None,
    );
    refused_facts.txns[0].calls = 0;
    refused_facts.txns[0].refusals = 1;
    let html = page(&refused_facts).into_string();
    assert!(
        html.contains("Observed in this window: 1 call · 1 failure · 1 refused"),
        "the window line returns when its counts differ from the receipt's: {html}"
    );
    assert!(
        html.contains(r#"<p class="receipt-pending">0 failures so far · 1 refused</p>"#),
        "a recorded refusal is a problem: {html}"
    );
}

/// An unretained transaction with observed failures: the Left block says the receipt is gone,
/// and only the non-zero failure count takes the error colour (finding 2's
/// `.receipt-clear` + `.receipt-alert` split).
#[test]
fn an_unretained_window_failure_is_alerted_inside_the_calm_call_count() {
    let at = BOOT + 10_000;
    let mut audit = Vec::new();
    audit.extend(txn_begin(10, at, "read the installer's config", "txn-9"));
    audit.push(tagged_begin(
        11,
        at + 1_000,
        "terminal.run",
        Some("session=session-1"),
        "txn-9",
    ));
    audit.push(tagged_end(11, at + 1_100, false, "txn-9"));
    let mut orphan = txn("txn-9", "read the installer's config", None, "unknown", at);
    orphan.retained = false;
    let html = page(&ledger(audit, vec![orphan], vec![], None)).into_string();

    assert!(
        html.contains(
            r#"<p class="receipt-clear">1 call in this window<span class="receipt-alert"> · 1 failure</span></p>"#
        ),
        "the call count is calm and the observed failure is the alert: {html}"
    );
}

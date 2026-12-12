//! Which entry is expanded: the working transaction, else the newest.

use super::*;

/// The ledger's one line per transaction, newest first, with the working one expanded.
#[test]
fn the_ledger_lists_one_line_per_transaction() {
    let at = BOOT + 10_000;
    let mut audit = Vec::new();
    audit.extend(txn_begin(10, at, "fix the parser", "txn-1"));
    audit.push(tagged_begin(
        11,
        at + 1_000,
        "terminal.run",
        Some("session=session-1"),
        "txn-1",
    ));
    audit.push(tagged_end(11, at + 2_000, true, "txn-1"));
    audit.extend(txn_begin(20, at + 30_000, "verify the suite", "txn-2"));
    audit.push(tagged_begin(21, at + 31_000, "files.list", None, "txn-2"));
    audit.push(tagged_end(21, at + 31_100, true, "txn-2"));
    let txns = vec![
        txn("txn-2", "verify the suite", None, "committed", at + 30_000),
        txn("txn-1", "fix the parser", Some("session-1"), "working", at),
    ];
    let html = page(&ledger(audit, txns, vec![], None)).into_string();

    assert_eq!(
        html.matches(r#"class="ledger-entry""#).count(),
        2,
        "one line per transaction: {html}"
    );
    assert!(
        html.contains("fix the parser") && html.contains("verify the suite"),
        "each line names its transaction's purpose: {html}"
    );
    assert!(
        html.contains(r#"href="?session=session-1&amp;txn=txn-2""#),
        "a receipt link keeps the document's session, so a reload lands on the same one: {html}"
    );
    // The working session entry is the document's one expanded entry; the machine transaction
    // in the secondary section has its own default expansion, which the reader only sees after
    // opening that section.
    let ledger_start = html.find(r#"id="ledger""#).expect("the ledger is drawn");
    let ledger_end = html
        .find(r#"class="older-activity""#)
        .expect("the secondary section follows the ledger");
    let session_ledger = &html[ledger_start..ledger_end];
    assert!(
        session_ledger.contains(r#"href="?session=session-1&amp;txn=txn-1""#),
        "the session ledger's receipt link carries both the session and the transaction: {session_ledger}"
    );
    assert_eq!(
        session_ledger.matches(r#"class="ledger-spread""#).count(),
        1,
        "one entry of the session's ledger is expanded: {session_ledger}"
    );
}

#[test]
fn the_working_transaction_is_the_expanded_entry() {
    let at = BOOT + 10_000;
    let audit = Vec::new();
    // The working record is older; the committed one is newer. Recency must not win.
    let txns = vec![
        txn("txn-2", "verify the suite", None, "committed", at + 30_000),
        txn("txn-1", "fix the parser", None, "working", at),
    ];
    let html = page(&ledger(audit, txns, vec![], None)).into_string();

    assert!(
        html.contains(r#"data-txn="txn-1" data-expanded="true""#),
        "the working transaction is expanded: {html}"
    );
    assert!(
        !html.contains(r#"data-txn="txn-2" data-expanded="true""#),
        "a committed transaction is not the default entry: {html}"
    );
}

/// The session ledger expands the working transaction; with none working, the newest one.
#[test]
fn the_session_ledger_expands_the_working_transaction_else_the_newest() {
    let at = BOOT + 10_000;
    let session = session_facts("session-1", "the operator", true);
    let mut txns = vec![
        txn(
            "txn-2",
            "verify the suite",
            Some("session-1"),
            "committed",
            at + 30_000,
        ),
        txn("txn-1", "fix the parser", Some("session-1"), "working", at),
    ];
    let html = page(&ledger(
        Vec::new(),
        txns.clone(),
        vec![session.clone()],
        None,
    ))
    .into_string();
    let session_ledger = session_ledger_of(&html);
    assert!(
        session_ledger.contains(r#"data-txn="txn-1" data-expanded="true""#),
        "the working transaction is expanded even though it is the older one: {session_ledger}"
    );
    assert!(
        !session_ledger.contains(r#"data-txn="txn-2" data-expanded="true""#),
        "the newer committed transaction is not: {session_ledger}"
    );

    txns[1].state = "committed".to_owned();
    txns[1].ended_at_ms = Some(at + 60_000);
    let html = page(&ledger(Vec::new(), txns, vec![session], None)).into_string();
    let session_ledger = session_ledger_of(&html);
    assert!(
        session_ledger.contains(r#"data-txn="txn-2" data-expanded="true""#),
        "with nothing working, the newest session entry is expanded: {session_ledger}"
    );
    assert!(
        !session_ledger.contains(r#"data-txn="txn-1" data-expanded="true""#),
        "the older one is not: {session_ledger}"
    );
}

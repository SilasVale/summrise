//! Device-scope transactions and the document's order of sections.

use super::*;

#[test]
fn a_device_scope_transaction_sits_in_the_collapsed_other_activity() {
    let html = {
        let at = BOOT + 10_000;
        let mut audit = Vec::new();
        audit.extend(txn_begin(10, at, "bump the release pointer", "txn-1"));
        audit.extend(txn_begin(20, at + 30_000, "verify the suite", "txn-2"));
        let txns = vec![
            txn("txn-1", "bump the release pointer", None, "working", at),
            txn(
                "txn-2",
                "verify the suite",
                Some("session-1"),
                "working",
                at + 30_000,
            ),
        ];
        page(&ledger(
            audit,
            txns,
            vec![session_facts("session-1", "the operator", true)],
            None,
        ))
        .into_string()
    };

    let ledger = html
        .find(r#"id="ledger""#)
        .expect("the session's ledger exists");
    let older = html
        .find(r#"class="older-activity""#)
        .expect("the secondary section exists");
    let transcript = html
        .find(r#"class="transcript""#)
        .expect("the call list exists");
    assert!(
        html[ledger..older].contains(r#"data-txn="txn-2""#)
            && !html[ledger..older].contains(r#"data-txn="txn-1""#),
        "the session's ledger holds only the session's work: {html}"
    );
    assert!(
        older < transcript && html[older..transcript].contains("bump the release pointer"),
        "the device-scope transaction is in the secondary section after the ledger: {html}"
    );
    let open_tag_end = html[older..].find('>').expect("the details' tag ends") + older;
    assert!(
        !html[older..=open_tag_end].contains(" open"),
        "the secondary section is collapsed by default: {}",
        &html[older..=open_tag_end]
    );
    // The group heading and its note are separate lines: an inline span after the h2 would
    // concatenate into "Machine the console, the panel…".
    assert!(
        html.contains(r#"<h2 class="ledger-group-head">Machine</h2>"#)
            && html.contains(
                r#"<p class="ledger-group-note">The console, the panel, the install door — and receipts from before this rule.</p>"#
            ),
        "the machine group names its scope on its own line: {html}"
    );
}

/// The document's order, and the rail's own state for the selected session.
#[test]
fn the_document_reads_work_session_sources_then_other_activity() {
    let at = BOOT + 10_000;
    let mut audit = Vec::new();
    audit.extend(txn_begin(10, at, "fix the parser", "txn-1"));
    audit.push(tagged_begin(11, at + 1_000, "files.read", None, "txn-1"));
    audit.push(tagged_end(11, at + 1_100, true, "txn-1"));
    audit.extend(txn_begin(20, at + 30_000, "verify the suite", "txn-2"));
    audit.push(tagged_begin(21, at + 31_000, "files.list", None, "txn-2"));
    audit.push(tagged_end(21, at + 31_100, true, "txn-2"));
    audit.push(begin(30, at + 40_000, "files.list", None));
    audit.push(end(30, at + 40_100, true, None));
    let txns = vec![
        txn("txn-1", "fix the parser", Some("session-1"), "working", at),
        txn("txn-2", "verify the suite", None, "committed", at + 30_000),
    ];
    let html = page(&ledger(
        audit,
        txns,
        vec![session_with_goal(
            "session-1",
            "the operator",
            "make the installer's config readable by the operator",
            "you",
        )],
        None,
    ))
    .into_string();

    let order = [
        r#"<section class="goal""#,
        r#"<section id="ledger""#,
        r#"<aside class="ledger-rail local-support""#,
        r#"<details class="older-activity""#,
        r#"<details id="all-activity""#,
        r#"<p class="activity-machine activity-counts""#,
    ];
    let mut last = 0;
    for needle in order {
        let offset = html
            .find(needle)
            .unwrap_or_else(|| panic!("the document draws {needle}: {html}"));
        assert!(
            last < offset,
            "{needle} comes after the section before it: {html}"
        );
        last = offset;
    }
    assert!(
        html.contains(r#"<a href="?session=session-1" aria-current="page">"#),
        "the rail links the selected session and marks it as the current page: {html}"
    );
}

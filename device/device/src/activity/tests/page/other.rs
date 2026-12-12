//! The other work on this machine: untransacted rows and the collapsed secondary section.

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

#[test]
fn an_unknown_row_is_visible_and_counted() {
    let at = BOOT + 10_000;
    let audit = vec![
        begin(1, at, "mystery.tool", None),
        end(1, at + 100, true, None),
    ];
    let html = page(&ledger(audit, vec![], vec![], None)).into_string();

    assert!(
        html.contains(
            r#"class="older-activity" data-group="older" data-transactions="0" data-unknown="1""#
        ),
        "the unknown row is counted in the section that draws it: {html}"
    );
    assert!(
        html.contains(r#"class="ledger-unknown-row""#)
            && html.contains(r#"data-kind="unknown""#)
            && html.contains("mystery.tool"),
        "the unknown row stays visible: {html}"
    );
    assert!(
        html.contains("Rows with no transaction"),
        "the page says where an ungrouped row sits: {html}"
    );
}

/// The production shape of an orphan: `http::txn_facts` enumerates the audit's transaction ids
/// and marks a registry-less one `retained: false`, with no counts and no purpose. The page must
/// carry that flag instead of fabricating a receipt with zero calls, and must not guess the
/// transaction's scope from a call's `session=` argument.
#[test]
fn an_orphan_group_says_receipt_not_retained() {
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
    audit.push(tagged_end(11, at + 1_100, true, "txn-9"));
    // The production shape: `txn_facts` joins the txn id to its `txn.begin` row in the same
    // tail, so the claim survives while the receipt does not.
    let mut orphan = txn("txn-9", "read the installer's config", None, "unknown", at);
    orphan.retained = false;
    orphan.calls = 0;
    orphan.failures = 0;
    orphan.refusals = 0;
    orphan.duration_ms = 0;
    let html = page(&ledger(
        audit,
        vec![orphan],
        vec![session_facts("session-1", "the operator", true)],
        None,
    ))
    .into_string();

    assert!(
        html.contains(r#"data-txn="txn-9""#) && html.contains(r#"data-retained="false""#),
        "the orphan group is drawn from the audit: {html}"
    );
    assert!(
        html.contains("receipt not retained"),
        "the orphan says its receipt is gone: {html}"
    );
    assert!(
        !html.contains("Committed.") && !html.contains("Aborted."),
        "a receipt the process does not hold declares no outcome: {html}"
    );
    let orphan_entry = {
        let start = html
            .find(r#"data-txn="txn-9""#)
            .expect("the orphan entry is drawn");
        let rest = &html[start..];
        &rest[..rest.find("</article>").expect("the entry closes")]
    };
    assert!(
        !orphan_entry.contains("0 calls · 0 failures") && !orphan_entry.contains("0 calls"),
        "no count is invented for a missing receipt: {orphan_entry}"
    );
    // The claim is retained in the tail even when the receipt is not: the purpose and its
    // author are shown, and only the receipt is missing.
    let ledger_start = html.find(r#"id="ledger""#).expect("the ledger is drawn");
    let ledger_end = html
        .find(r#"class="transcript""#)
        .expect("the call list follows the ledger");
    let ledger_html = &html[ledger_start..ledger_end];
    assert!(
        ledger_html.contains("read the installer's config")
            && ledger_html.contains("the install door")
            && !ledger_html.contains("(purpose not retained)"),
        "the claim from the audit's begin row keeps the header: {ledger_html}"
    );
    assert!(
        !html.contains(r#"data-group="machine""#) && html.contains(r#"data-group="unscoped""#),
        "an orphan's scope is unknown, so it is not guessed into Machine: {html}"
    );
    assert!(
        html.contains(r#"<h2 class="ledger-group-head">No session recorded</h2>"#)
            && html.contains(
                r#"<p class="ledger-group-note">The audit kept the work, not its scope.</p>"#
            ),
        "the group heading and its note are separate lines: {html}"
    );
}

/// The untransacted history is secondary and collapsed, never interleaved with the ledger.
#[test]
fn untransacted_rows_sit_in_a_collapsed_secondary_section() {
    let at = BOOT + 10_000;
    let mut audit = Vec::new();
    audit.extend(txn_begin(10, at, "fix the parser", "txn-1"));
    audit.push(tagged_begin(11, at + 1_000, "files.read", None, "txn-1"));
    audit.push(tagged_end(11, at + 1_100, true, "txn-1"));
    for index in 0..73u64 {
        let id = 100 + index * 2;
        let loose_at = at + 2_000 + index * 1_000;
        audit.push(begin(id, loose_at, "files.list", None));
        audit.push(end(id, loose_at + 50, true, None));
    }
    let txns = vec![txn(
        "txn-1",
        "fix the parser",
        Some("session-1"),
        "working",
        at,
    )];
    let html = page(&ledger(
        audit,
        txns,
        vec![session_facts("session-1", "the operator", true)],
        None,
    ))
    .into_string();

    let ledger = html
        .find(r#"id="ledger""#)
        .expect("the session's ledger is drawn");
    let older = html
        .find(r#"<details class="older-activity""#)
        .expect("the untransacted history is a secondary section");
    assert!(
        ledger < older,
        "the session's ledger closes before the secondary section: {html}"
    );
    let tag_end = html[older..].find('>').expect("the details' tag ends") + older;
    assert!(
        !html[older..=tag_end].contains(" open"),
        "the summary is the only line until a reader opens it: {}",
        &html[older..=tag_end]
    );
    let transcript = html
        .find(r#"class="transcript""#)
        .expect("the call list follows");
    let older_html = &html[older..transcript];
    assert!(
        older_html.contains("Other activity on this machine · 73 rows with no transaction"),
        "the summary says how much it holds and calls it secondary: {older_html}"
    );
    assert!(
        older_html.contains("Rows with no transaction") && older_html.contains("· 73 rows"),
        "the loose rows are named as a group of 73: {older_html}"
    );
    assert!(
        older_html.contains(
            "Not this session’s ledger: machine-scope work belongs to the console, the panel or the install door. Rows with no transaction may be session creation, exempt calls, pre-dispatch refusals or older records."
        ),
        "one sentence says why they are not the session's ledger: {older_html}"
    );
    assert_eq!(
        older_html.matches(r#"class="ledger-unknown-row""#).count(),
        73,
        "the rows themselves are still there: {older_html}"
    );
}

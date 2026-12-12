//! Which session the document is about, and how a `?txn`/`?session` query lands.

use super::*;

/// The selection rule's precedence: the working session, then the newest call, then the record.
#[test]
fn the_selection_rule_prefers_the_working_session_then_the_newest_then_the_record() {
    let at = BOOT + 10_000;
    let mut working = session_facts("session-working", "the operator", true);
    working.open_txn = Some("txn-1".to_owned());
    working.last_call_at_ms = Some(at);
    let mut idle = session_facts("session-idle", "you", true);
    idle.last_call_at_ms = Some(at + 60_000);
    let txns = vec![
        txn(
            "txn-1",
            "fix the parser",
            Some("session-working"),
            "working",
            at,
        ),
        txn(
            "txn-2",
            "read the record",
            Some("session-record"),
            "committed",
            at + 30_000,
        ),
    ];
    let mut facts = ledger(Vec::new(), txns, vec![working, idle], None);

    let html = page(&facts).into_string();
    assert!(
        html.contains(r#"data-goal="none" data-session="session-working""#),
        "the live session with an open transaction beats the newer idle one: {html}"
    );

    // Nothing is working: the newest last_call_at_ms wins.
    facts.sessions[0].open_txn = None;
    let html = page(&facts).into_string();
    assert!(
        html.contains(r#"data-goal="none" data-session="session-idle""#),
        "with no open transaction the session with the newest call wins: {html}"
    );

    // A `?session` only a ledger group names is still a session the record knows.
    facts.selected_session = Some("session-record".to_owned());
    let html = page(&facts).into_string();
    assert!(
        html.contains(r#"data-goal="unavailable" data-session="session-record""#),
        "a session the record only names in a ledger group is selectable: {html}"
    );
}

#[test]
fn a_transaction_query_in_another_session_explains_its_location() {
    let at = BOOT + 10_000;
    for explicit in [None, Some("session-b".to_owned())] {
        let mut facts = ledger(
            vec![],
            vec![
                txn(
                    "txn-a",
                    "first session work",
                    Some("session-a"),
                    "committed",
                    at,
                ),
                txn(
                    "txn-b",
                    "second session work",
                    Some("session-b"),
                    "committed",
                    at + 1_000,
                ),
            ],
            vec![],
            Some("txn-a"),
        );
        facts.selected_session = explicit;
        let html = page(&facts).into_string();
        assert!(
            html.contains(r#"data-session="session-b""#),
            "the selected session remains B"
        );
        assert!(
            html.contains("Transaction txn-a belongs to session session-a."),
            "{html}"
        );
        assert!(
            html.contains(r#"href="?session=session-a&amp;txn=txn-a""#),
            "a link opens the named transaction in its own session"
        );
        assert!(
            !html.contains(r#"data-txn="txn-a" data-expanded="true""#),
            "the query does not replace the current session"
        );
    }
}

#[test]
fn a_query_transaction_selects_another_expanded_entry() {
    let at = BOOT + 10_000;
    let txns = vec![
        txn("txn-2", "verify the suite", None, "committed", at + 30_000),
        txn("txn-1", "fix the parser", None, "working", at),
    ];
    let html = page(&ledger(Vec::new(), txns, vec![], Some("txn-2"))).into_string();

    assert!(
        html.contains(r#"data-txn="txn-2" data-expanded="true""#),
        "?txn=txn-2 expands the named entry: {html}"
    );
    assert!(
        !html.contains(r#"data-txn="txn-1" data-expanded="true""#),
        "the working default yields to the query: {html}"
    );
}

/// A transaction's session is the registry record's own fact. A step's `session=` argument is the
/// caller's flattened input, and it never moves a device-scope transaction into a session group.
#[test]
fn a_transactions_session_is_the_records_not_an_argument() {
    let at = BOOT + 10_000;
    let audit = vec![
        tagged_begin(
            11,
            at + 1_000,
            "terminal.run",
            Some("session=session-1"),
            "txn-1",
        ),
        tagged_end(11, at + 1_500, true, "txn-1"),
    ];
    let txns = vec![txn(
        "txn-1",
        "bump the release pointer",
        None,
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
        .find(r#"class="older-activity""#)
        .expect("the secondary section exists");
    assert!(
        !html[ledger..older].contains(r#"data-txn="txn-1""#),
        "the argument does not place the transaction on the session's ledger: {html}"
    );
    assert!(
        html[older..].contains(r#"class="ledger-machine""#)
            && html[older..].contains("bump the release pointer"),
        "the record's device scope wins, in the secondary section: {html}"
    );
}

/// A stale `?txn` link used to expand another transaction. The page says the named transaction is
/// not in this window, and expands nothing.
#[test]
fn a_stale_query_transaction_says_it_is_not_in_this_window() {
    let at = BOOT + 10_000;
    let txns = vec![txn("txn-1", "fix the parser", None, "working", at)];
    let html = page(&ledger(Vec::new(), txns, vec![], Some("txn-gone"))).into_string();

    assert!(
        html.contains("txn-gone") && html.contains("is not in this window"),
        "the page names the missing transaction instead of falling back: {html}"
    );
    assert!(
        !html
            .split_once("<body")
            .unwrap()
            .1
            .contains(r#"data-expanded="true""#),
        "a stale link must not expand the working or newest transaction: {html}"
    );
}

//! The selected session's ledger: entries, receipts, drift, expansion and the effects line.

use super::*;

/// A goal must remain the one page title; totals and the current purpose must be reachable
/// without opening historical or evidence disclosures.
#[test]
fn session_work_keeps_goal_purpose_and_visible_totals() {
    let at = BOOT + 10_000;
    let html = page(&ledger(
        vec![],
        vec![txn(
            "txn-current",
            "核实安装路径 /var/lib/summrise",
            Some("session-1"),
            "working",
            at,
        )],
        vec![session_with_goal(
            "session-1",
            "the operator",
            "让设备工作清楚可见",
            "you",
        )],
        None,
    ))
    .into_string();
    assert_eq!(html.matches("<h1 ").count(), 1);
    assert!(html.contains(r#"<h1 class="goal-title">让设备工作清楚可见</h1>"#));
    assert!(html.contains(r#"<h2 class="ledger-purpose">核实安装路径 /var/lib/summrise</h2>"#));
    let body = html.split_once("<body").unwrap().1;
    let nav = body.find(r##"href="#main""##).expect("skip is first");
    assert!(nav < body.find(r#"href="/activity""#).unwrap());
    assert!(
        body.contains(r#"<main id="main" class="activity-main" tabindex="-1">"#),
        "skip target can receive keyboard focus without entering the tab sequence"
    );
    let surface = body
        .find(r#"class="session-work""#)
        .expect("one integrated work surface");
    let goal = body.find(r#"class="goal""#).unwrap();
    let totals = body.find(r#"class="goal-totals""#).unwrap();
    let current = body.find(r#"id="ledger""#).unwrap();
    assert!(surface < goal && goal < totals && totals < current);
    assert!(
        !body[surface..current].contains("<details"),
        "goal and totals are visible"
    );
    assert!(body.contains("set by you"));
    assert!(body.contains("2 calls"));
    assert!(!body.contains(">CLAIM<"));
}

/// A failed historical declaration must not erase the refusal in current work or conceal
/// missing-receipt / execution-unknown evidence behind a success label.
#[test]
fn work_history_preserves_failure_and_unknown_evidence() {
    let at = BOOT + 10_000;
    let mut old = txn(
        "txn-old",
        "earlier check",
        Some("session-1"),
        "committed",
        at,
    );
    old.failures = 2;
    let mut current = txn(
        "txn-current",
        "current check",
        Some("session-1"),
        "working",
        at + 20_000,
    );
    current.failures = 1;
    current.refusals = 1;
    let audit = denied_call(11, at + 21_000, "files.write", "denied", "txn-current").to_vec();
    let html = page(&ledger(
        audit,
        vec![old, current],
        vec![session_facts("session-1", "you", true)],
        None,
    ))
    .into_string();
    let current = html
        .split_once(r#"data-txn="txn-current""#)
        .unwrap()
        .1
        .split_once("</article>")
        .unwrap()
        .0;
    let refusal = current
        .find(r#"class="current-refusal""#)
        .expect("current refusal is visible");
    assert!(current[..refusal].find("<details").is_none());
    assert!(current[refusal..].contains("1 refused"));
    let history = html
        .split_once(r#"class="work-history""#)
        .expect("Earlier work disclosure")
        .1;
    let summary = history.split_once("</summary>").unwrap().0;
    assert!(summary.contains("Earlier work") && summary.contains("2 failures"));
    assert!(history.contains("Committed.") && history.contains("Declared"));

    let mut orphan = txn("txn-orphan", "old command", None, "unknown", at);
    orphan.retained = false;
    orphan.calls = 0;
    let html = page(&ledger(
        vec![
            tagged_begin(21, at, "runs.exec", None, "txn-orphan"),
            tagged_end(21, at + 100, false, "txn-orphan"),
        ],
        vec![orphan],
        vec![],
        None,
    ))
    .into_string();
    assert!(html.contains("receipt not retained"));
    assert!(html.contains("processes 0 confirmed run (1 execution unknown)"));
    assert!(html.contains("Observed in this work"));
    assert!(html.contains("forwarding rules recorded"));
    assert!(!html.contains("goal succeeded"));
}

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

#[test]
fn an_expanded_entry_has_said_did_and_left() {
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
    audit.push(tagged_end(11, at + 1_500, false, "txn-1"));
    let mut txns = vec![txn(
        "txn-1",
        "fix the parser",
        Some("session-1"),
        "working",
        at,
    )];
    txns[0].failures = 1;
    let html = page(&ledger(audit, txns, vec![], None)).into_string();

    assert!(html.contains(r#"class="said""#), "the claim column: {html}");
    assert!(
        html.contains("Declared purpose by the install door"),
        "the purpose remains attributed to its author: {html}"
    );
    assert!(
        html.contains("the install door"),
        "the claim names its author: {html}"
    );
    assert!(
        html.contains(r#"class="did""#),
        "the observed-steps column: {html}"
    );
    assert!(
        html.contains(r#"class="step""#) && html.contains("terminal.run"),
        "the steps are the audit's rows: {html}"
    );
    assert!(
        html.contains(r#"class="left""#),
        "the receipt column: {html}"
    );
    assert!(
        html.contains("No receipt yet") && html.contains("1 failure so far"),
        "a working transaction has no receipt, and its failure count is the window's: {html}"
    );
}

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

/// **THE DOCUMENT FACE IS A ROLE, NOT A NEW SIZE (the light contract).** The transaction's purpose,
/// the receipt's headline and the page's brand word are the document; the test reads the named
/// rules in the rendered sheet, because a computed face is not a question a string can answer.
#[test]
fn the_ledger_purpose_is_set_in_the_document_face() {
    let at = BOOT + 1_000;
    let html = page(&ledger(
        vec![
            tagged_begin(1, at, "files.read", None, "txn-1"),
            tagged_end(1, at + 100, true, "txn-1"),
        ],
        vec![txn("txn-1", "fix the parser", None, "committed", at)],
        vec![],
        None,
    ))
    .into_string();
    assert!(
        html.contains(r#"<h2 class="ledger-purpose">fix the parser</h2>"#),
        "the purpose the claim declared is the line under its time: {html}"
    );
    let css = css_of(&html);
    for selector in [
        ".ledger-purpose",
        ".receipt-big",
        ".activity-brand .brand-name",
    ] {
        let declarations = rule(css, selector);
        assert!(
            declarations.contains("font-family:var(--font)"),
            "{selector} is the document face: {declarations}"
        );
    }
}

/// **EVERY CONTROL CARRIES THE VISIBLE ACCENT OUTLINE, ON BOTH RUST PAGES.** A link, a button, the
/// filter select and each disclosure summary of the ledger must show where the keyboard is. The
/// shipped 2 px outline (`--accent`, 4.84:1 on the paper) is the ring; the refraction halo alone
/// composites to 1.37:1 and is not a focus indicator. The panel's universal `:focus-visible`
/// declares the same block, and both keep a `CanvasText` fallback for forced-colors sessions,
/// which drop shadows and sometimes the author's colours.
#[test]
fn the_ledger_has_a_focus_ring_on_every_control() {
    let at = BOOT + 1_000;
    let html = page(&ledger(
        vec![
            tagged_begin(1, at, "files.read", None, "txn-1"),
            tagged_end(1, at + 100, true, "txn-1"),
        ],
        vec![txn("txn-1", "fix the parser", None, "committed", at)],
        vec![],
        None,
    ))
    .into_string();
    let css = css_of(&html);
    let focus = rule(css, "a:focus-visible");
    for selector in [
        "a:focus-visible",
        "button:focus-visible",
        "select:focus-visible",
        "summary:focus-visible",
    ] {
        assert!(
            focus.contains(selector),
            "{selector} is one of the controls the ring covers: {focus}"
        );
    }
    assert!(
        focus.contains("outline: 2px solid var(--accent)") && focus.contains("outline-offset: 2px"),
        "the focus ring is the shipped accent outline: {focus}"
    );
    assert!(
        !focus.contains("outline: none"),
        "the outline is not removed in favour of a 1.37:1 halo: {focus}"
    );
    let forced = forced_colors(css);
    assert!(
        forced.contains("outline: 2px solid CanvasText"),
        "a forced-colors session keeps a visible ring: {forced}"
    );
    for control in ["<a ", "<select", "<summary"] {
        assert!(
            html.contains(control),
            "the page draws the {control} control the ring must cover"
        );
    }
    // One system: the panel's own sheet declares exactly the same ring and fallback.
    let panel = rule(crate::panel::COMPONENTS, ":focus-visible");
    let declarations = |block: &str| {
        let open = block.find('{').expect("the rule opens");
        let close = block.rfind('}').expect("the rule closes");
        block[open + 1..close]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert_eq!(
        declarations(focus),
        declarations(panel),
        "the ledger and the panel draw one focus system: {focus} / {panel}"
    );
    assert!(
        forced_colors(crate::panel::COMPONENTS).contains("outline: 2px solid CanvasText"),
        "the panel keeps the same fallback"
    );
}

/// **THE EFFECTS TABLE IS THE CONTRACT.** Each of the ten steps below exercises one row of it:
/// a failed write wrote nothing, a running command still ran while a refused one did not,
/// `monitor.add` watches a port without binding one, and `files.read` and `terminal.*` are not
/// effects at all. The line is the transaction's own steps, all four printed, zero included.
///
/// The real failed-child path is covered through the dispatcher and HTTP route in `http`.
/// This table also retains the accepted provisional count for an allowed running command.
#[test]
fn the_effects_line_is_derived_from_the_transactions_own_steps() {
    let at = BOOT + 10_000;
    let mut audit = Vec::new();
    audit.extend(txn_begin(10, at, "make the importer idempotent", "txn-1"));
    audit.extend([
        tagged_begin(11, at + 1_000, "files.write", Some("path=a.toml"), "txn-1"),
        tagged_end(11, at + 1_100, true, "txn-1"),
        tagged_begin(12, at + 2_000, "files.write", Some("path=b.toml"), "txn-1"),
        tagged_failure(12, at + 2_100, "txn-1"),
        tagged_begin(13, at + 3_000, "files.read", Some("path=a.toml"), "txn-1"),
        tagged_end(13, at + 3_100, true, "txn-1"),
        tagged_begin(14, at + 4_000, "runs.exec", Some("cargo test"), "txn-1"),
        tagged_end(14, at + 4_500, true, "txn-1"),
        // No end line: still running, and it still ran.
        tagged_begin(15, at + 5_000, "runs.exec", Some("cargo fmt"), "txn-1"),
        // The policy denied this command before dispatch.
        denied_call(16, at + 6_000, "runs.exec", "denied", "txn-1")[0].clone(),
        denied_call(16, at + 6_000, "runs.exec", "denied", "txn-1")[1].clone(),
        tagged_begin(17, at + 7_000, "forward.add", None, "txn-1"),
        tagged_end(17, at + 7_100, true, "txn-1"),
        tagged_begin(18, at + 8_000, "monitor.add", None, "txn-1"),
        tagged_end(18, at + 8_100, true, "txn-1"),
        tagged_begin(19, at + 9_000, "browser.open", None, "txn-1"),
        tagged_end(19, at + 9_100, true, "txn-1"),
        tagged_begin(20, at + 10_000, "browser.open", None, "txn-1"),
        tagged_failure(20, at + 10_100, "txn-1"),
    ]);
    let html = page(&ledger(
        audit,
        vec![txn(
            "txn-1",
            "make the importer idempotent",
            Some("session-1"),
            "working",
            at,
        )],
        vec![session_facts("session-1", "the operator", true)],
        None,
    ))
    .into_string();

    assert!(
        html.contains(
            r#"<p class="effects" data-effects="files:1 processes:2 ports:1 windows:1" title="counted from the calls shown in this window">files 1 written · processes 2 run · forwarding rules recorded 1 · windows 1</p>"#
        ),
        "the effects line counts the transaction's own steps by the table: {html}"
    );
    assert!(
        html.contains("Observed in this window: 10 calls · 3 failures · 1 refused"),
        "the observed line counts every step, refusals included: {html}"
    );
}

#[test]
fn an_old_refused_run_reports_execution_uncertainty_without_a_gate_refusal() {
    let at = BOOT + 10_000;
    let audit = vec![
        tagged_begin(11, at, "runs.exec", Some("old command"), "txn-1"),
        tagged_end(11, at + 100, false, "txn-1"),
    ];
    let html = page(&ledger(
        audit,
        vec![txn(
            "txn-1",
            "retained work",
            Some("session-1"),
            "committed",
            at,
        )],
        vec![],
        None,
    ))
    .into_string();
    assert!(
        html.contains("processes 0 confirmed run (1 execution unknown)"),
        "{html}"
    );
    assert!(
        html.contains("Observed in this window: 1 call · 1 failure · 0 refused"),
        "{html}"
    );
}

/// **A DOOR-REFUSED COMMAND DID NOT RUN.** The gate's refusals (`txn_required`,
/// `txn_session_mismatch`, `txn_ended`) deny the begin and never reach the command, and their
/// end carries the gate's `error_kind`, not `"refused"`. `processes` counts what ran, so the
/// denied call is zero processes while the row itself stays drawn.
#[test]
fn a_door_refused_command_is_not_a_process() {
    let at = BOOT + 10_000;
    let mut audit = Vec::new();
    audit.extend(txn_begin(10, at, "publish the release", "txn-1"));
    audit.extend(denied_call(
        11,
        at + 1_000,
        "runs.exec",
        "txn_required",
        "txn-1",
    ));
    let html = page(&ledger(
        audit,
        vec![txn(
            "txn-1",
            "publish the release",
            Some("session-1"),
            "working",
            at,
        )],
        vec![session_facts("session-1", "the operator", true)],
        None,
    ))
    .into_string();

    assert!(
        html.contains(
            "files 0 written · processes 0 run · forwarding rules recorded 0 · windows 0"
        ),
        "a command the gate refused is not a process: {html}"
    );
    assert!(
        html.contains(r#"<div class="step" data-kind="fact" data-status="failed">"#)
            && html.contains("runs.exec"),
        "the refused call is still drawn as its row: {html}"
    );
}

/// **THE TOTALS ARE THE SESSION'S OWN.** Transactions are the selected session's groups; calls
/// and refusals are each retained receipt's totals; files written are the successful writes in
/// the session's groups. There is no port count here: a port is one transaction's effect.
#[test]
fn the_goal_totals_are_the_sessions_own() {
    let at = BOOT + 10_000;
    let mut audit = Vec::new();
    audit.extend(txn_begin(10, at, "fix the parser", "txn-1"));
    audit.extend(txn_begin(20, at + 30_000, "verify the suite", "txn-2"));
    audit.extend([
        tagged_begin(11, at + 1_000, "files.write", Some("path=a.toml"), "txn-1"),
        tagged_end(11, at + 1_100, true, "txn-1"),
    ]);
    let mut first = txn(
        "txn-1",
        "fix the parser",
        Some("session-1"),
        "committed",
        at,
    );
    first.calls = 2;
    first.failures = 1;
    let mut second = txn(
        "txn-2",
        "verify the suite",
        Some("session-1"),
        "committed",
        at + 30_000,
    );
    second.calls = 2;
    second.failures = 2;
    second.refusals = 1;
    let html = page(&ledger(
        audit,
        vec![first, second],
        vec![session_facts("session-1", "the operator", true)],
        None,
    ))
    .into_string();

    assert!(
        html.contains(
            r#"<p class="goal-totals" title="calls, failures and refusals are the receipts' totals; files written are the successful `files.write` calls in this window."><span class="goal-totals-label">Session totals</span> — 2 transactions · 4 calls · 3 failures · 1 refused · 1 file written</p>"#
        ),
        "the totals are the session's receipts and its own effects: {html}"
    );
}

/// **ONE CALL IS ONE CALL EVERYWHERE.** Every count site in the module speaks one plural rule;
/// the label-first effects line is the only deliberate exception.
#[test]
fn one_call_is_one_call_everywhere() {
    let at = BOOT + 10_000;
    let mut audit = Vec::new();
    audit.extend(txn_begin(10, at, "fix the parser", "txn-1"));
    audit.extend([
        tagged_begin(11, at + 1_000, "runs.exec", Some("cargo test"), "txn-1"),
        tagged_end(11, at + 1_100, false, "txn-1"),
        begin(30, at + 2_000, "files.list", None),
        end(30, at + 2_100, true, None),
    ]);
    let mut only = txn("txn-1", "fix the parser", Some("session-1"), "working", at);
    only.calls = 1;
    only.failures = 1;
    only.refusals = 0;
    let html = page(&ledger(
        audit,
        vec![only],
        vec![session_facts("session-1", "the operator", true)],
        None,
    ))
    .into_string();

    for line in [
        "1 failure so far · 0 refused",
        "1 transaction · 1 call",
        "1 row with no transaction",
    ] {
        assert!(html.contains(line), "the page says {line}: {html}");
    }
    for wrong in [
        "1 calls",
        "1 failures",
        "1 rows",
        "1 transactions",
        "1 files",
        "1 refusals",
    ] {
        assert!(!html.contains(wrong), "the page says {wrong}: {html}");
    }
}

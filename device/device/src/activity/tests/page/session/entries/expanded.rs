//! The expanded entry's content: the claim, the observed rows and the leaving.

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

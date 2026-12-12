//! The document title: the session's goal, or the honest reason there is none.

use super::*;

/// A session's goal is the document's title, with its claim and author above the ledger.
#[test]
fn a_sessions_goal_is_the_title_with_its_claim_and_author() {
    let at = BOOT + 10_000;
    let goal = "make the installer's config readable by the operator";
    let mut audit = Vec::new();
    audit.extend(txn_begin(10, at, "fix the parser", "txn-1"));
    audit.push(tagged_begin(11, at + 1_000, "files.read", None, "txn-1"));
    audit.push(tagged_end(11, at + 1_100, true, "txn-1"));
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
        vec![session_with_goal("session-1", "the operator", goal, "you")],
        None,
    ))
    .into_string();

    assert!(
        html.contains(r#"data-goal="set""#),
        "the document says its goal is set: {html}"
    );
    assert_eq!(
        html.matches(r#"<h1 class="goal-title">"#).count(),
        1,
        "the goal is the page's one h1, not a toolbar count: {html}"
    );
    assert!(
        html.contains(&format!(r#"<h1 class="goal-title">{goal}</h1>"#)),
        "the goal itself is the title: {html}"
    );
    assert!(
        html.contains("An authored session goal"),
        "the goal remains explicitly attributed as authored: {html}"
    );
    assert!(
        html.contains("set by you"),
        "the goal names its author: {html}"
    );
    let goal_at = html.find(goal).expect("the goal is drawn");
    let txn_at = html
        .find(r#"data-txn="txn-1""#)
        .expect("the session's transaction is a line");
    assert!(
        goal_at < txn_at,
        "the goal sits above the ledger it introduces: {html}"
    );
}

/// No goal is said, never filled in with the transaction's purpose.
#[test]
fn a_session_without_a_goal_says_so_and_never_borrows_the_purpose() {
    let at = BOOT + 10_000;
    let purpose = "fix the parser";
    let mut audit = Vec::new();
    audit.extend(txn_begin(10, at, purpose, "txn-1"));
    audit.push(tagged_begin(11, at + 1_000, "files.read", None, "txn-1"));
    audit.push(tagged_end(11, at + 1_100, true, "txn-1"));
    let txns = vec![txn("txn-1", purpose, Some("session-1"), "working", at)];
    let html = page(&ledger(
        audit,
        txns,
        vec![session_facts("session-1", "the operator", true)],
        None,
    ))
    .into_string();

    assert!(
        html.contains(r#"data-goal="none""#),
        "the document says the session has no goal: {html}"
    );
    assert!(
        html.contains(r#"<h1 class="goal-title none">No goal set for this session.</h1>"#),
        "the absence is said in the body face: {html}"
    );
    let goal_at = html
        .find(r#"class="goal""#)
        .expect("the goal block is drawn");
    let ledger_at = html
        .find(r#"id="ledger""#)
        .expect("the session's ledger follows the goal");
    let goal_block = &html[goal_at..ledger_at];
    assert!(
        !goal_block.contains(purpose),
        "the transaction's purpose stays in its own row, never the title: {goal_block}"
    );
    let css = css_of(&html);
    assert!(
        rule(css, ".goal .goal-title").contains("font-family:var(--font)"),
        "a real goal is the document face: {}",
        rule(css, ".goal .goal-title")
    );
}

/// No session is one line, not seventy-three rows.
#[test]
fn no_session_is_one_honest_line_and_the_empty_record_says_nothing_ran() {
    let html = page(&transcript(vec![], NOW)).into_string();

    assert!(
        html.contains(r#"data-goal="no-session""#),
        "the document has no session: {html}"
    );
    assert!(
        html.contains("No session on this machine — nothing has been run yet."),
        "the empty record says exactly that: {html}"
    );
    assert_eq!(
        html.matches("<h1 ").count(),
        1,
        "the honest statement is the document's one h1: {html}"
    );
    assert!(
        !html.contains(r#"class="ledger-entry""#),
        "an empty record draws no entry: {html}"
    );
}

/// A record with rows but no session does not claim nothing ran.
#[test]
fn no_session_with_a_record_names_the_record_not_a_fresh_machine() {
    let at = BOOT + 10_000;
    let mut audit = Vec::new();
    for index in 0..73u64 {
        let id = 100 + index * 2;
        let loose_at = at + index * 1_000;
        audit.push(begin(id, loose_at, "files.list", None));
        audit.push(end(id, loose_at + 50, true, None));
    }
    let html = page(&transcript(audit, NOW)).into_string();

    assert!(
        html.contains("No session on this machine — the work in this record names no session."),
        "a record with rows is not a fresh machine: {html}"
    );
    assert!(
        !html.contains("nothing has been run yet"),
        "the page never claims nothing ran above a record of rows: {html}"
    );
}

#[test]
fn an_empty_period_says_nothing_has_been_run() {
    let html = page(&ledger(Vec::new(), Vec::new(), vec![], None)).into_string();

    assert!(
        html.contains(r#"data-state="empty""#),
        "an audit with no lines is empty: {html}"
    );
    assert!(
        html.contains(r#"data-goal="no-session""#)
            && html.contains("No session on this machine — nothing has been run yet."),
        "the document says the machine has run nothing: {html}"
    );
    assert!(
        !html.contains(r#"class="ledger-entry""#)
            && !html.contains(r#"class="older-activity""#)
            && !html.contains("No receipt yet"),
        "an empty period invents no entry and no secondary section: {html}"
    );
}

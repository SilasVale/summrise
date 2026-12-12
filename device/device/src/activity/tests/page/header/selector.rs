//! The session selector and the record's list of sessions.

use super::*;

#[test]
fn a3_local_workspace_keeps_session_navigation_beside_the_work_record() {
    let html = page(&ledger(
        vec![],
        vec![txn(
            "txn-work",
            "Inspect runtime",
            Some("session-1"),
            "working",
            BOOT,
        )],
        vec![session_with_goal(
            "session-1",
            "you",
            "Repair this machine",
            "you",
        )],
        None,
    ))
    .into_string();
    let body = html.split_once("<body").unwrap().1;
    let navigation = body
        .split_once("aria-label=\"Local navigation\"")
        .expect("local navigation landmark")
        .1
        .split_once("</nav>")
        .unwrap()
        .0;
    assert!(navigation.contains("href=\"/activity\" aria-current=\"page\""));
    assert!(navigation.contains("href=\"/panel\""));
    let primary = body
        .split_once("aria-label=\"Session work\"")
        .expect("work record region")
        .1
        .split_once("</article>")
        .unwrap()
        .0;
    assert!(primary.contains("Repair this machine"));
    assert!(primary.contains("id=\"ledger\""));
    let support = body
        .split_once("aria-label=\"Session navigation and sources\"")
        .expect("supporting landmark")
        .1
        .split_once("</aside>")
        .unwrap()
        .0;
    assert!(support.contains("?session=session-1"));
    assert!(support.contains("How to read this record"));
    assert!(body.contains("id=\"all-activity\""));
    assert!(body.contains("id=\"feed\""));
    assert_eq!(body.matches("<h1 ").count(), 1);
}

/// An unreadable record must say what it cannot know: the body states the consequence, and the
/// rail calls its own list unavailable rather than printing "no session" (an unknown as an
/// absence).
#[test]
fn an_unreadable_record_says_the_session_list_is_unknown() {
    let mut facts = transcript(Vec::new(), BOOT);
    facts.audit = None;
    let html = page(&facts).into_string();
    assert!(
        html.contains(r#"<h1 class="goal-none">The record is unreadable.</h1>"#),
        "the page states the record's state as its title: {html}"
    );
    assert!(
        html.contains(
            "The machine's audit could not be read, so this page cannot say what the session did."
        ),
        "the unreadable state explains itself instead of leaving a bare title: {html}"
    );
    assert!(
        html.contains("The session list is unavailable — the record is unreadable."),
        "an unreadable record does not claim there is no session: {html}"
    );
    assert!(
        !html.contains("No session on this machine."),
        "unknown is not printed as absence: {html}"
    );
}

/// An unknown `?session` is the page's own title, and the known sessions stay reachable in the
/// rail (the panel's missing-session state is the sibling of this one). The h1 carries the
/// page-title scale from its own rule, not from the shared `.local-workspace h1`.
#[test]
fn a_missing_session_is_the_page_title_and_the_record_still_offers_its_sessions() {
    let at = BOOT + 10_000;
    let mut facts = ledger(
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
    facts.selected_session = Some("session-missing".to_owned());
    let html = page(&facts).into_string();

    assert!(
        html.contains(
            r#"<h1 class="goal-missing">Session session-missing is not in this record.</h1>"#
        ),
        "the missing session is stated as the document's title: {html}"
    );
    assert!(
        html.contains(r#"data-missing-session="session-missing""#),
        "the state is declared in the goal block: {html}"
    );
    assert!(
        !html.contains("Session totals"),
        "no totals are summed for a session the record does not know: {html}"
    );
    assert!(
        !html.contains(r#"id="ledger""#),
        "no ledger is drawn for a session the record does not know: {html}"
    );
    assert!(
        html.contains(r#"href="?session=session-1""#),
        "the known session remains reachable in the rail: {html}"
    );
    // The state must not depend on the shared `.local-workspace h1` rule winning by cascade.
    // A selector list does NOT pool specificity: `.goal-title.none, .goal-none, .goal-missing`
    // left the missing h1 at (0,1,0) — still weaker than `.local-workspace h1` (0,1,1) — so the
    // sizes matched only while the shared rule declared the same token. Every variant now has
    // an own scoped selector, `.goal <variant>`, i.e. (0,2,0).
    let missing_scale = rule(STYLES, ".goal .goal-missing");
    assert!(
        missing_scale.contains("font-size:var(--fs-xl)"),
        "the missing-session h1 wins its page-title scale itself: {missing_scale}"
    );
    let missing_colour = rule(STYLES, ".goal .goal-missing { color");
    assert!(
        missing_colour.contains("color:var(--error);"),
        "the missing-session h1 is the alarm colour: {missing_colour}"
    );
    for selector in [".goal .goal-title", ".goal .goal-none"] {
        assert!(
            rule(STYLES, selector).contains("font-size:var(--fs-xl)"),
            "the activity sheet states the page scale for {selector}: {STYLES}"
        );
    }
    assert!(
        !STYLES.contains(".goal-title.none, .goal-none, .goal-missing"),
        "the losing selector-list grouping must not come back: {STYLES}"
    );
    assert!(
        !STYLES.contains("\n  .goal-missing {"),
        "no bare .goal-missing rule may carry the alarm state: {STYLES}"
    );
}

/// Session navigation is drawn once beside the focused work, before the full call transcript.
#[test]
fn the_session_selector_is_drawn_once_beside_the_work() {
    let html = page(&ledger(
        Vec::new(),
        Vec::new(),
        vec![session_facts("session-1", "the operator", true)],
        None,
    ))
    .into_string();
    assert_eq!(
        html.matches(r#"class="ledger-rail local-support""#).count(),
        1,
        "the sessions, legend and record are drawn once, never duplicated beneath the ledger: {html}"
    );
    let rail = html
        .find(r#"class="ledger-rail local-support""#)
        .expect("the rail is drawn");
    let transcript = html
        .find(r#"class="transcript""#)
        .expect("the call list is drawn");

    let goal = html
        .find(r#"<section class="goal""#)
        .expect("the goal exists");
    assert!(
        goal < rail && rail < transcript,
        "session selection is beside the focused work and before the transcript"
    );
    assert!(html[rail..transcript].contains(r#"href="?session=session-1""#));
}

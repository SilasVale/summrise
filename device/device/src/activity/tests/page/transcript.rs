//! The call-by-call transcript disclosure and its rows.

use super::*;

#[test]
fn the_transcript_page_renders_calls_and_turns_from_the_audit() {
    let at = BOOT + 1_000;
    let audit = vec![
        begin(1, at, "files.list", None),
        end(1, at + 100, true, None),
        begin(2, at + 10_000, "runs.exec", Some("echo one")),
        end(2, at + 10_400, true, Some("run-1")),
        // The begin is outside the bounded window: the end cannot become a call with a tool.
        end(3, at + 10_500, false, None),
    ];
    let mut facts = transcript(audit, at + 20_000);
    let html = page(&facts).into_string();

    assert_eq!(
        html.matches(r#"class="activity-turn""#).count(),
        2,
        "two calls ten seconds apart are two turns: {html}"
    );
    let first = html
        .find(r#"data-id="1""#)
        .expect("the first call is a row");
    let second = html
        .find(r#"data-id="2""#)
        .expect("the second call is a row");
    assert!(first < second, "the rows are oldest first: {html}");
    assert!(!html.contains("timeline-day"), "no day groups: {html}");
    assert!(
        html.contains(r#"<span class="activity-tool">unknown</span>"#),
        "an orphan end is a row with no tool: {html}"
    );
    let orphan = row(&html, 3);
    assert!(
        orphan.contains(r#"data-group="other""#) && orphan.contains(r#"data-status="failed""#),
        "the orphan end is an other-group failed row: {orphan}"
    );
    assert!(
        !html.contains("data-truncated"),
        "an uncut tail says nothing about older lines: {html}"
    );

    facts.truncated = true;
    let cut = page(&facts).into_string();
    assert!(
        cut.contains("data-truncated"),
        "a cut tail says older lines exist: {cut}"
    );

    let empty = page(&transcript(vec![], NOW)).into_string();
    assert!(
        empty.contains(r#"data-state="empty""#),
        "an audit with no lines is empty: {empty}"
    );
    assert!(empty.contains("No call has been recorded"));

    let mut unreadable = transcript(vec![], NOW);
    unreadable.audit = None;
    // A live session still selects the document, but an unreadable record has no totals to say.
    unreadable.sessions = vec![session_facts("session-1", "the operator", true)];
    let unreadable = page(&unreadable).into_string();
    assert!(
        unreadable.contains(r#"data-state="unreadable""#),
        "an audit that cannot be read is not empty: {unreadable}"
    );
    assert!(unreadable.contains("could not be read"));
    assert!(
        !unreadable.contains(r#"<p class="goal-totals""#),
        "an unreadable record prints no totals: {unreadable}"
    );
}

#[test]
fn the_transcript_page_escapes_the_tool_name_it_reads() {
    let at = BOOT + 1_000;
    let audit = vec![
        begin(1, at, "<img src=x onerror=alert(1)>", None),
        end(1, at + 100, true, None),
    ];
    let html = page(&transcript(audit, at + 200)).into_string();

    assert!(
        html.contains("&lt;img src=x onerror=alert(1)&gt;"),
        "the tool is escaped: {html}"
    );
    assert!(
        !html.contains("<img src=x"),
        "the raw attribute never reaches the page: {html}"
    );
}

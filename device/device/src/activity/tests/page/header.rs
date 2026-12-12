//! The document's header and rail: the goal title, the no-session line, the counts and the session selector.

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

#[test]
fn the_activity_page_carries_the_tool_groups_and_the_counts() {
    let at = BOOT + 1_000;
    let audit = vec![
        begin(1, at, "runs.exec", Some("echo one")),
        end(1, at + 100, true, Some("run-1")),
        begin(2, at + 1_000, "runs.list", None),
        end(2, at + 1_100, false, None),
        begin(3, at + 2_000, "terminal.write", Some("session=session-1")),
        end(3, at + 2_100, true, None),
        begin(4, at + 3_000, "files.read", None),
        end(4, at + 3_100, true, None),
        begin(5, at + 4_000, "screen.capture", None),
        end(5, at + 4_100, true, None),
    ];
    let html = page(&transcript(audit, at + 5_000)).into_string();

    assert!(html.contains(r#"data-total="5""#), "five rows: {html}");
    assert!(
        html.contains(r#"data-failed="1""#),
        "one end says failed: {html}"
    );
    assert!(
        html.contains(r#"data-count-total="5""#) && html.contains(r#"data-count-failed="1""#),
        "the numbers the view applies to the header are server-rendered: {html}"
    );
    let ended = row(&html, 1);
    assert!(
        ended.contains(r#"data-end-seq=""#) && !ended.contains(r#"data-end-seq="null""#),
        "a completed row's page metadata carries its end sequence: {ended}"
    );
    for (group, count) in [("runs", 2), ("terminal", 1), ("files", 1), ("other", 1)] {
        assert!(
            html.contains(&format!(r#"data-group="{group}" data-count="{count}""#)),
            "the {group} count is {count}: {html}"
        );
    }
    for value in ["all", "runs", "terminal", "files", "other"] {
        assert!(
            html.contains(&format!(r#"<option value="{value}""#)),
            "the filter offers {value}: {html}"
        );
    }
}

#[test]
fn the_activity_page_has_one_palette() {
    let html = page(&transcript(vec![], NOW)).into_string();
    assert!(
        !html.contains("data-theme"),
        "the page declares no theme attribute"
    );
    assert!(
        !html.contains(r#"id="theme""#),
        "the page offers no theme button"
    );
    assert!(!html.contains("summrise-theme"), "the page stores no theme");
    assert!(
        !html.contains(r#":root[data-theme="dark"]"#),
        "the shared sheet carries no dark block"
    );
    assert!(
        html.contains("color-scheme: light"),
        "the one palette is light"
    );
}

#[test]
fn the_terminal_is_a_link_not_a_pane() {
    let html = page(&ledger(Vec::new(), Vec::new(), vec![], None)).into_string();

    assert!(
        html.contains(r#"<a class="terminal-link" href="/panel#terminal">terminal ↗</a>"#),
        "the header links to the terminal's own page: {html}"
    );
    assert!(
        !html.contains("term-host") && !html.contains("xterm"),
        "the activity page embeds no terminal pane: {html}"
    );
}

#[test]
fn the_side_rail_names_sessions_holders_and_the_legend() {
    let mut session = session_facts("session-1", "the operator", true);
    session.open_txn = Some("txn-1".to_owned());
    let html = page(&ledger(Vec::new(), Vec::new(), vec![session], None)).into_string();

    assert!(
        html.contains(r#"class="ledger-rail local-support""#),
        "the rail: {html}"
    );
    assert!(
        html.contains("session-1") && html.contains("the operator"),
        "the rail names the session and its holder: {html}"
    );
    assert!(
        html.contains(r#"class="session-dot live""#),
        "a live session carries the live dot: {html}"
    );
    assert!(
        html.contains("claim — what the AI says it is doing")
            && html.contains("fact — what the machine observed"),
        "the rail's legend tells claims from facts: {html}"
    );
    assert!(
        html.contains(r#"data-record-rows=""#) && html.contains("bounded tail"),
        "the rail states the record's bound: {html}"
    );
    assert!(
        html.contains(
            r#"<p class="rail-record" data-record-rows="0">0 rows in this bounded tail</p>"#
        ),
        "the rail prints its count once, not twice: {html}"
    );
}

#[test]
fn a_long_token_id_is_attributed_by_its_first_eight_characters() {
    const TOKEN: &str = "21b2931637748caebf7128f87bcd500bc509e239938df85c2ec64fe57b7cc209";
    let holder = summrise_core::Holder {
        kind: summrise_core::HolderKind::Token,
        token_id: Some(TOKEN.to_owned()),
    };
    let label = panel::holder_label(&holder);
    let session = session_with_goal("session-1", &label, "Round 27 live proof", &label);
    let mut txn = txn(
        "txn-1",
        "Round 27 live proof",
        Some("session-1"),
        "committed",
        BOOT + 10_000,
    );
    txn.author = label;
    let html = page(&ledger(Vec::new(), vec![txn], vec![session], None)).into_string();

    let rail = html
        .find(r#"<span class="rail-holder">"#)
        .expect("the rail names the holder");
    assert!(
        html[rail..].starts_with(r#"<span class="rail-holder">token 21b29316</span>"#),
        "the rail prints the token's first eight characters, not its hash: {}",
        &html[rail..]
    );
    assert!(
        !html.contains(TOKEN),
        "the 64-character token id is nowhere on the page: {html}"
    );
}

#[test]
fn a_short_token_id_is_unchanged_in_the_rail() {
    let holder = summrise_core::Holder {
        kind: summrise_core::HolderKind::Token,
        token_id: Some("srm_7f".to_owned()),
    };
    let label = panel::holder_label(&holder);
    let html = page(&ledger(
        Vec::new(),
        Vec::new(),
        vec![session_facts("session-1", &label, true)],
        None,
    ))
    .into_string();

    assert!(
        html.contains(r#"<span class="rail-holder">token srm_7f</span>"#),
        "a short id is shown whole, not shortened: {html}"
    );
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

/// The Activity document is a device page too: its sheet ends with the same S5 light layer
/// the panel appends, and the workspace scope on its body is what lets the layer apply.
#[test]
fn the_page_ends_with_the_s5_device_layer() {
    let html = page(&transcript(vec![], NOW)).into_string();
    assert!(
        html.contains(r#"<body class="activity-page local-workspace""#),
        "the S5 scope matches the page body"
    );
    let css = css_of(&html);
    assert!(
        css.ends_with(panel::S5_DEVICE),
        "the S5 layer is the last declaration block"
    );
    assert!(!css.contains("data-theme"), "one light theme, no toggle");
}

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

/// The header names the machine and the running release, and keeps live honest.
#[test]
fn the_header_names_the_host_the_release_and_the_live_state() {
    let html = page(&transcript(vec![], NOW)).into_string();
    let header = header_of(&html);

    assert!(
        header.contains(r#"data-host="DESKTOP-9VH92BJ""#)
            && header.contains(r#"data-version="2.0.15""#)
            && header.contains(r#"data-channel="canary""#),
        "the header carries the machine's own name and the launcher's release facts: {header}"
    );
    assert!(
        header.contains("DESKTOP-9VH92BJ") && header.contains("2.0.15"),
        "the host pill and the release are drawn: {header}"
    );
    assert!(
        header
            .contains(r#"<span id="activity-state" role="status" aria-live="polite">live</span>"#),
        "the live state is the span the view script rewrites: {header}"
    );
    assert!(
        !header.contains("last 200"),
        "the header is identity, not the machine-wide toolbar: {header}"
    );
}

/// A refused token used to reload the page, which answered 403 again: an endless loop.
/// The loop now stops after bounded failures, states the reason and leaves one manual Reload.
#[test]
fn the_view_script_stops_polling_instead_of_reloading_forever() {
    assert!(VIEW_SCRIPT.contains("function stopWithError(reason)"));
    assert!(VIEW_SCRIPT.contains("stopped = true"));
    assert!(VIEW_SCRIPT.contains("activity-error"));
    assert!(VIEW_SCRIPT.contains("activity-reload"));
    // The only automatic reload left is the bfcache restore (pageshow persisted): every poll
    // or run-detail refusal stops with a reason instead of reloading.
    assert_eq!(
        VIEW_SCRIPT.matches("reloadPage();").count(),
        1,
        "only the bfcache restore may reload the page automatically"
    );
    assert!(!VIEW_SCRIPT.contains("reloadPage();\n        return;"));

    let html = page(&transcript(vec![], NOW)).into_string();
    assert!(
        html.contains(r#"id="activity-error" role="alert" hidden"#),
        "the page carries the error note the view script fills: {html}"
    );
    assert!(
        html.contains(r#"id="activity-reload""#),
        "the page carries the manual Reload: {html}"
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

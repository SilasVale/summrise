use super::*;

#[test]
fn the_workspace_escapes_the_tool_name_it_reads_from_the_audit() {
    let mut facts = facts();
    facts.audit = Some(vec![
        begin(
            1,
            1_761_566_400_000,
            "<script>alert(1)</script>",
            "loopback",
        ),
        end(1, 1_761_566_401_000, true, None, "loopback"),
    ]);
    let html = page(&facts, Some("machine"), "test-boot").into_string();
    assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(!html.contains("<script>alert(1)</script>"));
}

#[test]
fn the_workspace_says_when_it_is_empty_bounded_or_unreadable() {
    let mut empty = facts();
    empty.audit = Some(Vec::new());
    // M0-T6: the closed empty set is E1–E7 (AI Ops UI §6). A named Session with no rows is
    // E5 (filter empty); the machine window is E1. No near-synonym is generated for either.
    let html = page(&empty, None, "test-boot").into_string();
    assert!(html.contains("No steps match these filters."));
    assert!(html.contains("data-empty-key=\"E5\""));
    let machine = page(&empty, Some("machine"), "test-boot").into_string();
    assert!(machine.contains("No call has been recorded on this machine yet."));
    assert!(machine.contains("data-empty-key=\"E1\""));
    assert!(!html.contains("No call has been recorded for this Session."));
    assert!(!html.contains("older lines are not shown"));

    let mut bounded = facts();
    bounded.audit_truncated = true;
    let html = page(&bounded, None, "test-boot").into_string();
    assert!(html.contains("The newest 200 lines; older lines are not shown."));

    let mut unreadable = facts();
    unreadable.audit = None;
    let html = page(&unreadable, None, "test-boot").into_string();
    assert!(html.contains("id=\"workspace-unreadable\""));
    assert!(!html.contains("No call has been recorded on this machine."));
    // Unknown is not zero: an unreadable audit has no counts to report, so the counts row is
    // suppressed rather than printing "0 calls 0 failures 0 refused" beside the note.
    assert!(
        !html.contains("class=\"workspace-counts\""),
        "an unreadable audit must not print a counts row: {html}"
    );
    assert!(
        !html.contains("0 failures"),
        "an unreadable audit must not print zero failures: {html}"
    );
    let mut readable = facts();
    readable.audit = Some(Vec::new());
    let html = page(&readable, None, "test-boot").into_string();
    assert!(
        html.contains("class=\"workspace-counts\""),
        "a readable audit still reports its counts: {html}"
    );
}

#[test]
fn the_workspace_caps_the_event_page_without_drawing_raw_timeline_rows() {
    let noon = local_noon(2026, 11, 6);
    let mut facts = facts();
    facts.audit = Some(calls_on_one_day(60, noon));
    let html = page(&facts, Some("machine"), "test-boot").into_string();
    // The same feed is painted in the Activity preset and the Timeline pane; count within the
    // Timeline pane so the bound is asserted per surface, not over both panes at once.
    let work = html.split("data-view-pane=\"work\"").nth(1).unwrap();
    assert_eq!(
        work.matches("class=\"workspace-event ops-card\"").count(),
        50
    );
    assert_eq!(work.matches("data-ui-card=").count(), 50);
    assert!(html.contains("Newest 50 of 60 calls in this window."));
    assert!(!html.contains("<li class=\"timeline-row"));
}

#[test]
fn the_workspace_keeps_machine_actions_below_activity_and_live_view() {
    let html = page(&facts(), None, "test-boot").into_string();
    let activity = html.find("id=\"workspace-events\"").expect("activity");
    let terminal = html.find("id=\"terminal-pane\"").expect("live Terminal");
    let machine = html
        .find("id=\"machine-details\"")
        .expect("machine details");
    assert!(activity < terminal && terminal < machine);
    let details = details_block(&html, "machine-details");
    for id in [
        "console-settings",
        "mcp",
        "maintenance",
        "machine-diagnostics",
    ] {
        assert!(details.contains(&format!("id=\"{id}\"")));
    }
}

#[test]
fn an_empty_page_says_there_are_no_sessions_events_or_readable_state() {
    let mut facts = facts();
    facts.sessions.clear();
    facts.events.clear();
    facts.audit = Some(Vec::new());
    facts.state = None;
    facts.console_attempt = None;
    facts.console_url = None;

    let html = page(&facts, None, "test-boot").into_string();

    assert!(html.contains("No live session on this machine."));
    assert!(html.contains("No event has been recorded on this machine."));
    assert!(html.contains("No call has been recorded on this machine yet."));
    assert!(
        !html.contains(r#"id="no-events" hidden"#),
        "the empty-state line is visible when there is no event"
    );
    assert!(html.contains("unreadable"));
    // **THE OLD TEST PINNED THE LIE**: it asserted a green "connected" chip for a page whose
    // facts carry no attempt at all. No note means nothing was observed, not that the link works.
    assert!(html.contains(r#"<span id="console-chip" class="chip muted">"#));
    assert!(!html.contains(r#"<span id="console-chip" class="chip ok">"#));
}

#[test]
fn workspace_render_enrollment_outcome_opens_its_parent_disclosures() {
    for (outcome, class) in [
        (EnrollOutcome::Enrolled, "ok"),
        (EnrollOutcome::Failed("token_conflict".to_owned()), "error"),
    ] {
        let html = enroll_result(&facts(), outcome, None, "test-boot").into_string();
        assert!(opening_tag(&html, "machine-details").contains(" open"));
        let status = html
            .find(&format!("class=\"enroll-status {class}\""))
            .expect("the outcome banner is rendered");
        let parent = html[..status]
            .rfind("<details")
            .expect("the banner has a disclosure parent");
        let end = html[parent..].find('>').expect("the parent opens") + parent;
        assert!(
            html[parent..=end].contains(" open"),
            "the outcome is visible without opening a parent disclosure: {}",
            &html[parent..=end]
        );
    }
    let plain = page(&facts(), None, "test-boot").into_string();
    assert!(!opening_tag(&plain, "machine-details").contains(" open"));
}

#[test]
fn the_enrollment_banner_reports_success_and_names_the_failure_code() {
    let enrolled =
        enroll_result(&facts(), EnrollOutcome::Enrolled, None, "test-boot").into_string();
    assert!(enrolled.contains(r#"class="enroll-status ok""#));
    assert!(enrolled.contains("Enrolled."));
    assert!(
        enrolled.contains(r#"<details class="secondary" open>"#),
        "the linked console's outcome is visible after the redirect"
    );

    let failed = enroll_result(
        &facts(),
        EnrollOutcome::Failed("token_conflict".to_owned()),
        None,
        "test-boot",
    )
    .into_string();
    assert!(failed.contains(r#"class="enroll-status error""#));
    assert!(failed.contains("Enrolment failed (token_conflict)"));
    assert!(failed.contains("Replace an existing enrollment"));
}

#[test]
fn the_token_path_and_read_command_follow_the_data_directory() {
    let (file, command) = token_facts("/var/lib/summrise/");
    assert_eq!(file, "/var/lib/summrise/token");
    assert_eq!(command, "cat \"/var/lib/summrise/token\"");

    let (file, command) = token_facts(r"C:\ProgramData\Summrise\data\\");
    assert_eq!(file, r"C:\ProgramData\Summrise\data\token");
    assert_eq!(
        command,
        "Get-Content \"C:\\ProgramData\\Summrise\\data\\token\""
    );
}

#[test]
fn the_diagnostics_copy_is_a_report_of_the_same_facts() {
    let text = diagnostics(&facts());

    assert!(text.contains("version 2.0.3  channel canary  sha256 b1946ac92492d2347c6235b4d2611184"));
    assert!(text.contains("pid 4242"));
    assert!(text.contains("console link: retried after 2 failed attempts — the tunnel was down"));
    assert!(text.contains("last verdict: verified the baseline booted at 2026-10-27T11:00:00Z"));
    assert!(text.contains("terminal.create allow → ok"));
    assert!(text.contains("  repair"));
}

/// The local navigation and the skip target stay available in the same workspace.
#[test]
fn the_page_frame_keeps_one_main_and_reachable_local_navigation() {
    let html = page(&facts(), None, "test-boot").into_string();
    let body = html.split_once("<body").unwrap().1;
    let skip = body.find("href=\"#content\"").expect("skip target");
    let sidebar = body
        .find("class=\"local-sidebar\"")
        .expect("desktop navigation");
    let menu = body
        .find("class=\"local-mobile-menu\"")
        .expect("phone disclosure");
    let main = body
        .find("<main id=\"content\" tabindex=\"-1\">")
        .expect("focusable main");
    assert!(skip < sidebar && sidebar < menu && menu < main);
    assert_eq!(body.matches("<main ").count(), 1);
    assert!(body[sidebar..main].contains("class=\"local-tabbar\""));
    assert!(!body[sidebar..main].contains("class=\"final-machine-card\""));
    assert!(!body[sidebar..main].contains("aria-label=\"Workspace views\""));
}

#[test]
fn the_workspace_summary_names_holder_goal_and_open_transaction() {
    let mut facts = facts();
    facts.sessions = vec![SessionFacts {
        kind: "pty".to_owned(),
        shell: "bash".to_owned(),
        id: "session-1".to_owned(),
        holder: "token srm_7f".to_owned(),
        goal: Some("ship the installer".to_owned()),
        goal_by: Some("token srm_7f".to_owned()),
        open_txn: Some("txn-9".to_owned()),
        open_purpose: Some("verify the suite".to_owned()),
        last_call: Some("terminal.write".to_owned()),
        last_call_at_ms: Some(1_761_566_403_000),
        alive: true,
    }];
    let html = page(&facts, None, "test-boot").into_string();
    let start = html
        .find("class=\"workspace-session-summary\"")
        .expect("session summary");
    let summary = &html[start..html[start..].find("</div>").unwrap() + start];
    assert!(summary.contains("session-1") && summary.contains("token srm_7f"));
    assert!(summary.contains("ship the installer") && summary.contains("CLAIM"));
    assert!(summary.contains("txn-9"));
    assert!(summary.contains("terminal.write"));
}

/// **THE COLLAPSED MACHINE DETAILS READ AS ONE CONTROL, NOT TWO GLUED WORDS — AND THE NATIVE
/// MARKER STAYS BESIDE THE LABEL AT EVERY WIDTH.** Two inline spans with no spacer rendered
/// "Machine detailsConnection · Build · …". The gap is the hint's own inline `margin-left`; the
/// summary has no block, flex or grid wrapper, so there is nothing full-width for the native
/// list-item marker to be pushed above (a 390px flex row did exactly that: marker, label and
/// hints became three lines). The summary itself stays `list-item`, so it is still a native
/// disclosure rather than a hand-drawn one.
#[test]
fn the_collapsed_machine_details_keep_the_label_apart_from_its_sections() {
    let html = page(&facts(), None, "test-boot").into_string();
    let details = details_block(&html, "machine-details");
    let summary = details.split("</summary>").next().expect("the summary");
    assert_eq!(
        summary.matches("<span").count(),
        2,
        "the label and the hints are the summary's only children: {summary}"
    );
    assert!(
        summary.contains(r#"<span>Machine details</span><span class="hint">"#),
        "the inline label is followed directly by the inline hints: {summary}"
    );
    assert!(
        summary.contains("Connection · Build · Updates · Diagnostics"),
        "the collapsed line keeps its section hints: {summary}"
    );
    assert!(
        !summary.contains("machine-details-summary"),
        "no block/flex wrapper can orphan the native marker above the label: {summary}"
    );
    let native = workspace_rule(".machine-details > summary");
    assert!(
        !native.contains("display:flex")
            && !native.contains("display:grid")
            && !native.contains("display:inline-flex"),
        "the summary keeps its native list-item marker: {native}"
    );
    let gap = workspace_rule(".machine-details > summary > .hint");
    assert!(
        gap.contains("margin-left:var(--sp-3)"),
        "the separation is the hint's inline margin, not a layout row: {gap}"
    );
}

/// **THE EMPTY TERMINAL CANVAS IS AN EMPTY STATE, NOT THE PAGE'S LARGEST OBJECT.** A fixed 20rem
/// canvas with one centered sentence dominated the Live view and pushed the AI activity pane
/// below the fold at 390px. The canvas still expands to 20rem the moment a terminal attaches
/// (the host is no longer `:empty`); only the placeholder state is compact.
#[test]
fn the_empty_terminal_canvas_is_compact_and_expands_when_attached() {
    let placed = rule(COMPONENTS, ".term-host");
    assert!(
        placed.contains("height: calc(20rem - 2 * var(--sp-2) - 2px)"),
        "an attached terminal still gets the 20rem canvas: {placed}"
    );
    let empty = rule(COMPONENTS, ".term-host:empty");
    assert!(
        empty.contains("height: calc(10rem - 2 * var(--sp-2) - 2px)"),
        "the placeholder canvas is compact: {empty}"
    );
    assert!(
        rule(COMPONENTS, ".term-host:empty + .term-empty").contains("display:grid"),
        "the empty overlay is tied to the empty host, not a second terminal surface"
    );
    let mut empty_facts = facts();
    empty_facts.sessions.clear();
    let html = page(&empty_facts, None, "test-boot").into_string();
    assert!(
        html.contains("class=\"term-empty-label\">No pty or serial session is attached."),
        "the compact state still says what is missing: {html}"
    );
    assert!(
        html.contains("id=\"term-empty-pty\""),
        "the empty state carries a real next action: {html}"
    );
    assert!(
        html.contains(
            "id=\"term-close\" class=\"term-close btn-tone-danger\" type=\"button\" disabled"
        ),
        "a Close with no session to close is disabled at first paint: {html}"
    );
    assert!(
            COMPONENTS.contains(
                ".btn-tone-danger:disabled, .btn-secondary:disabled, .term-close:disabled { color: var(--disabled-fg)"
            ),
            "a disabled Close also reads as disabled at rest, not only on click"
        );
}

/// **THE BROWSER'S ACTION ROW HAS A PRIMARY ACTION.** Navigate / Close tab / Stop browser were
/// three identical equal-weight buttons. Navigate is the pane's commit action and now uses the
/// panel's measured primary pair; the two secondary controls stay neutral so the row reads in
/// the order it acts.
#[test]
fn the_browser_action_row_has_a_primary_navigate() {
    let navigate = workspace_rule("#browser-navigate");
    assert!(
        navigate.contains("background:var(--accent-solid)")
            && navigate.contains("color:var(--accent-fg)"),
        "Navigate is the primary action: {navigate}"
    );
    let actions = workspace_rule(".browser-actions button");
    assert!(
        actions.contains("background:var(--surface)"),
        "the secondary controls stay neutral: {actions}"
    );
}

/// **THE AI ACTIVITY PANE HAS ONE COUNT, NOT TWO.** A bare "1" badge in the pane head duplicated
/// the "1 call · 0 failures · 0 refused" row below it, read like an unread badge, and printed a
/// confident "0" on the unreadable-audit page. The counts row is the single, labelled place a
/// count appears.
#[test]
fn the_activity_pane_head_does_not_duplicate_the_counts_row() {
    let html = page(&facts(), None, "test-boot").into_string();
    let start = html
        .find("id=\"workspace-events\"")
        .expect("the activity pane");
    let activity = &html[start..];
    let head = activity.split("</header>").next().expect("the pane head");
    assert!(head.contains("AI activity"), "{head}");
    assert!(
        !head.contains("class=\"chip"),
        "the pane head carries no duplicate count badge: {head}"
    );
    assert!(
        activity.contains("class=\"workspace-counts\""),
        "the labelled counts row remains the one count"
    );
}

/// One workspace rule by its exact opening selector, out of the shared sheet the page embeds.
fn workspace_rule(selector: &str) -> String {
    let needle = format!("{selector} {{");
    let css = style_sheet();
    let at = css
        .find(&needle)
        .unwrap_or_else(|| panic!("the sheet styles {selector}"));
    let open = at + needle.len() - 1;
    let close = css[open..].find('}').expect("the rule closes") + open;
    css[at..=close].to_owned()
}

/// An unclassified tool keeps its own name and the generic `other` group; it is never dropped.
#[test]
fn the_workspace_keeps_an_unknown_tool_explicit() {
    let mut facts = facts();
    let at = 1_761_566_402_500u64;
    facts.audit = Some(vec![
        begin(1, at, "mystery.tool", "loopback"),
        end(1, at + 100, true, None, "loopback"),
    ]);
    let html = page(&facts, Some("machine"), "test-boot").into_string();
    assert!(html.contains("data-group=\"other\""));
    assert!(html.contains("mystery.tool"));
}

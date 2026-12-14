use super::*;

#[test]
fn workspace_render_shell_has_activity_live_tabs_and_no_timeline() {
    let html = page(&facts(), None, "test-boot").into_string();
    let body = html.split_once("<body").unwrap().1;

    assert_eq!(body.matches("<h1").count(), 1);
    assert!(body.contains("<main id=\"content\" tabindex=\"-1\">"));
    for id in [
        "workspace-events",
        "live-tabs",
        "terminal-pane",
        "browser-pane",
        "files-pane",
        "session-select",
        "follow-current",
    ] {
        assert!(body.contains(&format!("id=\"{id}\"")), "missing {id}");
    }
    let follow = opening_tag(body, "follow-current");
    assert!(follow.contains("aria-pressed=\"true\""));
    assert!(body.split("<a ").skip(1).any(|link| {
        link.contains("href=\"?view=work&amp;session=session-1\"")
            && link.contains("data-session=\"session-1\"")
    }));
    // R10-365: Activity is a first-class destination of the single rail; the typed-card rows
    // must be present, while the legacy raw `timeline-row` stays forbidden.
    assert!(body.contains("data-machine-view=\"activity\""));
    assert!(body.contains("data-view-pane=\"activity\""));
    // Either the typed-card renderer or a closed empty key owns the timeline region; the old
    // assertion only proved what was absent, never that the Ops surface was actually rendered.
    assert!(body.contains("data-ui-card=") || body.contains("data-empty-key="));
    assert!(!body.contains("<li class=\"timeline-row"));
    assert!(opening_tag(body, "terminal-pane").contains("data-session=\"session-1\""));
}

#[test]
fn workspace_render_live_ssh_selection_is_attached() {
    let mut facts = facts();
    facts.sessions[0].kind = "ssh".to_owned();
    let html = page(&facts, None, "test-boot").into_string();
    assert!(opening_tag(&html, "terminal-pane").contains("data-session=\"session-1\""));
}

#[test]
fn workspace_render_stale_closed_selection_is_not_replaced() {
    let mut facts = facts();
    facts.sessions[0].alive = false;
    let html = page(&facts, Some("session-1"), "test-boot").into_string();
    assert!(opening_tag(&html, "terminal-pane").contains("data-session=\"session-1\""));
}

/// P7: the rail's dot is colour only; the live/ended state it encodes is also text, so the
/// state is not conveyed by colour alone (WCAG 1.4.1).
#[test]
fn workspace_session_rail_states_live_or_ended_in_text() {
    let live = page(&facts(), None, "test-boot").into_string();
    let link = live
        .split("term-session-link rail-item")
        .nth(1)
        .expect("the live session rail link");
    assert!(
        link.contains(r#"<span class="sr-only">live, </span>"#),
        "a live session states its state: {link}"
    );

    let mut facts = facts();
    facts.sessions[0].alive = false;
    let ended = page(&facts, None, "test-boot").into_string();
    let link = ended
        .split("term-session-link rail-item")
        .nth(1)
        .expect("the ended session rail link");
    assert!(
        link.contains(r#"<span class="sr-only">ended, </span>"#),
        "an ended session states its state: {link}"
    );
}

#[test]
fn workspace_render_unknown_explicit_selection_is_not_replaced() {
    let html = page(&facts(), Some("session-missing"), "test-boot").into_string();
    assert!(opening_tag(&html, "terminal-pane").contains("data-session=\"session-missing\""));
}

#[test]
fn workspace_render_keeps_machine_actions_and_closed_serial_details() {
    let html = page(&facts(), None, "test-boot").into_string();
    let machine = details_block(&html, "machine-details");

    for marker in [
        "action=\"/panel/enroll\"",
        "action=\"/api/panel/update\"",
        "id=\"update-now\"",
        "id=\"update-status\"",
        "id=\"local-config\"",
        "id=\"copy-local\"",
        ">Diagnostics<",
        "id=\"state\"",
        "id=\"events\"",
    ] {
        assert!(machine.contains(marker), "Machine details lacks {marker}");
    }
    let serial = details_block(&html, "term-serial-details");
    assert!(serial.contains("<summary>Open serial…</summary>"));
    assert!(!opening_tag(&html, "term-serial-details").contains(" open"));
    assert!(serial.contains("id=\"term-port\""));
    assert!(serial.contains("id=\"term-baud\""));
    assert!(serial.contains("id=\"term-serial\""));
}

/// P8: the update check is a real request; it disables its control while in flight and says
/// what is happening, so a double submit cannot start two checks.
#[test]
fn the_update_check_has_a_busy_state_and_cannot_double_submit() {
    let js = include_str!("../../../assets/panel-workspace.js");
    for snippet in [
        "form[action='/api/panel/update']",
        "updateButton.disabled = true",
        "updateButton.setAttribute(\"aria-busy\", \"true\")",
        "updateButton.textContent = \"Checking for updates…\"",
        "window.addEventListener(\"pageshow\"",
    ] {
        assert!(
            js.contains(snippet),
            "the update busy state needs {snippet}"
        );
    }
}

/// J5-A3: a failing poll retries a bounded number of times, then says the feed is stale
/// instead of rescheduling itself forever (a rotated token would poll a 403 every second).
#[test]
fn the_workspace_poll_retry_is_bounded_and_says_when_it_is_stale() {
    let js = include_str!("../../../assets/panel-workspace.js");
    assert!(
        js.contains("const WORKSPACE_RETRY_LIMIT = 3"),
        "the retry is bounded: {js}"
    );
    assert!(
        js.contains("workspaceFailures += 1"),
        "failures are counted"
    );
    assert!(
        js.contains("workspaceFailures < WORKSPACE_RETRY_LIMIT"),
        "the loop stops rescheduling at the limit"
    );
    assert!(
        js.contains("Live updates stale. Reload to retry."),
        "the stopped loop says how to retry"
    );
}

/// A11y S2: the phone Work sheet is `role=dialog aria-modal=true`, so Tab must stay inside the
/// detail while it is open, and closing must return focus to the row that opened it.
#[test]
fn the_phone_work_sheet_traps_tab_and_restores_focus() {
    // Git checks this asset out with CRLF on Windows; normalise before matching the
    // multi-line snippets below so the source-shape assertion is line-ending agnostic.
    let js = include_str!("../../../assets/panel-workspace.js").replace("\r\n", "\n");
    for snippet in [
        "function sheetFocusStops()",
        "event.key !== \"Tab\"",
        "sheetDetail.contains(active)",
        "event.preventDefault();\n      last.focus();",
        "event.preventDefault();\n      first.focus();",
        "sheetTrigger.focus();",
        "sheetMaster.removeAttribute(\"inert\")",
    ] {
        assert!(js.contains(snippet), "the modal sheet needs {snippet}");
    }
}

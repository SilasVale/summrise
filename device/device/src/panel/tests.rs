use super::*;
use crate::console::RetryNote;
use serde_json::json;

pub(super) fn facts() -> PanelFacts {
    let audit = vec![
        json!({
            "id": 1,
            "ts_ms": 1_761_566_400_000u64,
            "event": "begin",
            "tool": "terminal.create",
            "decision": "allow",
            "transport": "panel"
        }),
        json!({
            "id": 1,
            "ts_ms": 1_761_566_401_000u64,
            "event": "end",
            "ok": true,
            "transport": "panel"
        }),
        json!({ "ts_ms": 1_761_566_402_000u64, "event": "repair" }),
        json!({
            "id": 2,
            "ts_ms": 1_761_566_402_000u64,
            "event": "begin",
            "tool": "runs.exec",
            "decision": "allow",
            "transport": "console"
        }),
        json!({
            "id": 2,
            "ts_ms": 1_761_566_403_000u64,
            "event": "end",
            "ok": false,
            "error_kind": "refused",
            "transport": "console"
        }),
    ];
    let events = audit.clone();
    PanelFacts {
        version: "2.0.3".to_owned(),
        channel: "canary".to_owned(),
        sha256: "b1946ac92492d2347c6235b4d2611184".to_owned(),
        pid: 4242,
        data_dir: "/var/lib/summrise".to_owned(),
        mcp_endpoint: "http://127.0.0.1:18080/mcp".to_owned(),
        token_file: "/var/lib/summrise/token".to_owned(),
        token_command: "cat \"/var/lib/summrise/token\"".to_owned(),
        state: Some(json!({
            "schema": 1,
            "update": {
                "phase": "idle",
                "to": null,
                "outcome": null,
                "lastResultAtMs": null
            },
            "lastVerdict": {
                "outcome": "verified",
                "detail": "the baseline booted",
                "ts": "2026-10-27T11:00:00Z"
            }
        })),
        events,
        audit: Some(audit),
        audit_truncated: false,
        console_attempt: Some(RetryNote {
            attempts: 2,
            reason: "the tunnel was down".to_owned(),
        }),
        console_url: Some("https://console.example.test".to_owned()),
        sessions: vec![SessionFacts {
            kind: "pty".to_owned(),
            shell: "bash".to_owned(),
            id: "session-1".to_owned(),
            holder: "the panel".to_owned(),
            goal: None,
            goal_by: None,
            open_txn: None,
            open_purpose: None,
            last_call: None,
            last_call_at_ms: None,
            alive: true,
        }],
        txns: Vec::new(),
        panel_token: "a".repeat(64),
    }
}

fn opening_tag<'a>(html: &'a str, id: &str) -> &'a str {
    let start = html
        .find('<')
        .and_then(|_| html.find(&format!("id=\"{id}\"")))
        .unwrap_or_else(|| panic!("the page has {id}"));
    let start = html[..start].rfind('<').expect("the element opens");
    let end = html[start..].find('>').expect("the opening tag closes") + start;
    &html[start..=end]
}

fn details_block<'a>(html: &'a str, id: &str) -> &'a str {
    let start = html
        .find(&format!("<details id=\"{id}\""))
        .unwrap_or_else(|| panic!("the page has details {id}"));
    let mut cursor = start;
    let mut depth = 0;
    while cursor < html.len() {
        let next_open = html[cursor..].find("<details").map(|at| cursor + at);
        let next_close = html[cursor..].find("</details>").map(|at| cursor + at);
        match (next_open, next_close) {
            (Some(open), Some(close)) if open < close => {
                depth += 1;
                cursor = open + "<details".len();
            }
            (_, Some(close)) => {
                depth -= 1;
                cursor = close + "</details>".len();
                if depth == 0 {
                    return &html[start..cursor];
                }
            }
            (Some(open), None) => {
                depth += 1;
                cursor = open + "<details".len();
            }
            (None, None) => break,
        }
    }
    panic!("details {id} closes")
}

#[test]
fn call_pairs_preserves_restart_orphan_and_malformed_line_semantics() {
    let audit = vec![
        serde_json::Value::Null,
        json!({ "event": "begin", "tool": "terminal.write" }),
        json!({ "id": 9, "event": "end", "ok": true }),
        json!({ "id": 7, "event": "begin", "tool": "terminal.write" }),
        json!({ "id": 8, "event": "begin", "tool": "runs.exec" }),
        json!({ "id": 8, "event": "end", "ok": false }),
        json!({ "id": 7, "event": "begin", "tool": "files.read" }),
        json!({ "id": 7, "event": "end", "ok": true }),
    ];

    let pairs: Vec<_> = call_pairs(&audit)
        .into_iter()
        .map(|(begin, end)| {
            (
                begin.get("id").and_then(serde_json::Value::as_u64),
                end.and_then(|line| line.get("id").and_then(serde_json::Value::as_u64)),
            )
        })
        .collect();
    assert_eq!(
        pairs,
        vec![(Some(7), None), (Some(8), Some(8)), (Some(7), Some(7))]
    );
}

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
    let js = include_str!("../../assets/panel-workspace.js");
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
    let js = include_str!("../../assets/panel-workspace.js");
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
    let js = include_str!("../../assets/panel-workspace.js").replace("\r\n", "\n");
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

#[test]
fn a3_local_workspace_keeps_navigation_tasks_and_support_reachable() {
    let html = page(&facts(), None, "test-boot").into_string();
    let body = html.split_once("<body").unwrap().1;
    let navigation = body
        .split_once("aria-label=\"Machine navigation\"")
        .expect("the single four-destination rail")
        .1
        .split_once("</nav>")
        .unwrap()
        .0;
    // Exactly one current route per nav surface; the runtime JS keeps one page token per
    // document. All four destinations are present exactly once on this surface.
    assert_eq!(navigation.matches("aria-current=\"page\"").count(), 1);
    for view in ["overview", "activity", "live", "machine"] {
        assert!(
            navigation.contains(&format!("data-machine-view=\"{view}\"")),
            "{view}"
        );
    }
    assert!(body.contains("data-active-view=\"true\""));
    assert!(body.contains("href=\"/panel\""));
    assert!(body.contains("href=\"/activity\""));
    assert!(!body.contains("aria-label=\"Workspace views\""));
    assert!(!navigation.contains(&facts().panel_token));
    assert!(body.contains("id=\"workspace-events\""));
    assert!(body.contains("id=\"terminal-pane\""));
    let machine = details_block(body, "machine-details");
    assert!(machine.contains("id=\"console-settings\""));
    assert!(machine.contains("id=\"mcp\""));
    assert!(machine.contains("id=\"maintenance\""));
    assert!(machine.contains("id=\"machine-diagnostics\""));
    assert!(machine.contains("id=\"state\""));
    assert!(machine.contains("id=\"update-now\""));
    assert_eq!(body.matches("<main ").count(), 1);
    assert_eq!(body.matches("<h1").count(), 1);
}

#[test]
fn console_action_opens_external_destination_without_retargeting_local_actions() {
    let linked = facts();
    let html = page(&linked, None, "test-boot").into_string();
    let anchors: Vec<_> = html
        .split("<a ")
        .skip(1)
        .map(|link| link.split_once("</a>").unwrap().0)
        .collect();
    let console = anchors
        .iter()
        .find(|link| link.ends_with(">Open console"))
        .expect("linked machine has a console action");
    assert!(console.contains("href=\"https://console.example.test\""));
    assert!(
        console.contains("target=\"_blank\""),
        "external console must use the existing new-window navigation door: {console}"
    );
    assert!(console.contains("rel=\"noopener noreferrer\""));
    assert!(!console.contains(&linked.panel_token));
    for link in anchors
        .iter()
        .filter(|link| link.contains("href=\"#") || link.contains("href=\"/"))
    {
        assert!(
            !link.contains("target="),
            "local navigation stays in this page: {link}"
        );
    }
    assert!(anchors
        .iter()
        .any(|link| link.contains("href=\"/panel?view=machine#machine-details\"")));

    let mut unlinked = linked;
    unlinked.console_url = None;
    let html = page(&unlinked, None, "test-boot").into_string();
    assert!(!html.contains(">Open console</a>"));
    let enroll = html
        .split("<a ")
        .skip(1)
        .map(|link| link.split_once("</a>").unwrap().0)
        .find(|link| link.ends_with(">Enroll this machine"))
        .expect("unlinked machine keeps local enrollment entry");
    assert!(enroll.contains("href=\"/panel?view=machine#enroll-form\""));
    assert!(!enroll.contains("target="));
}

// Removing the skip destination, serial labels, protected actions or visible primary enrollment
// would leave keyboard operators unable to find or safely use the same machine controls.
#[test]
fn panel_navigation_and_forms_preserve_operator_actions() {
    let mut first = facts();
    first.console_url = None;
    first.console_attempt = None;
    let html = page(&first, None, "test-boot").into_string();
    let body = html.split("<body").nth(1).unwrap();
    let first_link = body
        .split("<a ")
        .nth(1)
        .unwrap()
        .split("</a>")
        .next()
        .unwrap();
    assert!(
        first_link.contains("href=\"#content\""),
        "skip is the first link"
    );
    assert!(html.contains("data-machine-view=\"overview\" data-active-view=\"true\""));
    assert!(html.contains("data-machine-view=\"machine\""));
    assert!(
        html.contains("href=\"/activity\""),
        "the /activity alias stays in Work"
    );
    assert_eq!(html.matches("<h1").count(), 1);
    assert!(html.contains("<main id=\"content\" tabindex=\"-1\">"));
    assert!(html.contains("<label for=\"term-port\">Serial port</label>"));
    assert!(html.contains("<label for=\"term-baud\">Baud rate</label>"));
    assert!(html.contains(
        "class=\"final-btn\" href=\"/panel?view=machine#enroll-form\">Enroll this machine</a>"
    ));
    for (action, fields) in [
        (
            "/panel/enroll",
            vec![
                "panel_token",
                "console_url",
                "code",
                "force",
                "allow_plaintext",
            ],
        ),
        ("/api/panel/update", vec!["panel_token"]),
    ] {
        let form = html
            .split("<form ")
            .skip(1)
            .find(|form| form.contains(&format!("action=\"{action}\"")))
            .unwrap()
            .split("</form>")
            .next()
            .unwrap();
        for field in fields {
            assert!(
                form.contains(&format!("name=\"{field}\"")),
                "{action}: {field}"
            );
        }
        assert!(form.contains(&format!("value=\"{}\"", first.panel_token)));
    }
    assert!(
        !html.contains("id=\"sidebar-copy-status\""),
        "the sidebar copy action is gone"
    );
    assert!(html.contains("id=\"machine-copy-status\" role=\"status\""));
    assert!(
        !html.contains("id=\"copy-status\""),
        "copy-status id must be unique per instance"
    );
    let connected = page(&facts(), None, "test-boot").into_string();
    assert!(connected.contains(
            "class=\"final-btn\" href=\"https://console.example.test\" target=\"_blank\" rel=\"noopener noreferrer\">Open console</a>"
        ));
    let sections: Vec<_> = [
        "id=\"workspace-events\"",
        "id=\"terminal\"",
        "id=\"machine-details\"",
        "id=\"console-settings\"",
        "id=\"mcp\"",
        "id=\"maintenance\"",
        "id=\"machine-diagnostics\"",
    ]
    .iter()
    .map(|id| html.find(id).expect(id))
    .collect();
    assert!(sections.windows(2).all(|pair| pair[0] < pair[1]));
}

/// **THE PANEL IS ON THE SAME TYPE SCALE, BY NAME.** Eighteen declarations resolved to seven
/// sizes no reader could rank, because the panel used `rem` while the console used `px` and no
/// gate read either. The first fix pinned the pixels; this one pins the shared steps themselves
/// (`--fs-2xs` … `--fs-xl`), so the two surfaces cannot drift apart again — a raw pixel value is
/// now the failure, not a value outside a list.
#[test]
fn the_panel_uses_the_shared_type_scale() {
    const ALLOWED: [&str; 9] = [
        "--fs-2xs",
        "--fs-xs",
        "--fs-sm",
        "--fs-base",
        "--fs-md",
        "--fs-lg",
        "--fs-xl",
        "--fs-goal",
        "--fs-purpose",
    ];
    let mut rest = COMPONENTS;
    let mut seen = std::collections::BTreeSet::new();
    while let Some(at) = rest.find("font-size:") {
        let after = &rest[at + "font-size:".len()..];
        let end = after.find([';', '}']).unwrap_or(after.len());
        let value = after[..end].trim();
        if !value.starts_with("inherit") {
            seen.insert(value.to_owned());
            assert!(
                ALLOWED.iter().any(|token| value.contains(token)),
                "font-size:{value} is not one of the shared steps {ALLOWED:?}"
            );
        }
        rest = &after[end..];
    }
    assert!(!seen.is_empty(), "the panel declares no font sizes at all");
}

/// **SPACING IS THE RHYTHM, AND THE RHYTHM IS THE TOKENS.** Sixty-one padding, margin and gap
/// declarations used ten pixel values; nine of them were exactly the shared steps and the tenth
/// (32) was a step the scale was missing. They are tokens now, and a bare length in one of those
/// properties is the failure.
#[test]
fn the_panel_uses_the_shared_spacing_steps() {
    const PROPERTIES: [&str; 5] = ["padding", "margin", "gap", "row-gap", "column-gap"];
    let mut rest = COMPONENTS;
    let mut seen = 0;
    while let Some(at) = PROPERTIES
        .iter()
        .filter_map(|name| rest.find(&format!("{name}:")))
        .min()
    {
        let after = &rest[at..];
        let end = after.find([';', '}']).unwrap_or(after.len());
        let declaration = &after[..end];
        seen += 1;
        assert!(
            !declaration.contains("px"),
            "spacing is written in pixels: {declaration}"
        );
        rest = &after[end..];
    }
    assert!(seen > 0, "the panel declares no spacing at all");
}

/// **A TRACKING VALUE IS A STEP, NOT A NUMBER.** The panel set 0.08, 0.05 and -0.02 by hand while
/// the console set 0.05, 0.04 and -0.011: six numbers for three intents, and nothing read either
/// sheet. The steps are tokens now (`--tracking-eyebrow`, `--tracking-label`, `--tracking-tight`),
/// and a bare length here is the failure.
#[test]
fn the_panel_uses_the_shared_tracking_steps() {
    let mut rest = COMPONENTS;
    let mut seen = 0;
    while let Some(at) = rest.find("letter-spacing:") {
        let after = &rest[at + "letter-spacing:".len()..];
        let end = after.find([';', '}']).unwrap_or(after.len());
        let value = after[..end].trim();
        seen += 1;
        assert!(
            value.starts_with("var(--tracking-") || value == "normal" || value == "inherit",
            "letter-spacing:{value} is not a shared step"
        );
        rest = &after[end..];
    }
    assert!(seen > 0, "the panel declares no letter spacing at all");
}

/// The panel's primary action and its console chip were the two places the surface claimed
/// something the tokens or the process could not back up.
#[test]
fn the_primary_action_and_the_console_chip_tell_the_truth() {
    let css = COMPONENTS;
    assert!(
        css.contains("background: var(--accent-solid); color: var(--accent-fg)"),
        "the submit button must be the measured pair: --accent is a foreground, not a fill"
    );
    assert!(
        !css.contains("background: var(--accent); color: #fff"),
        "a fill drawn in the accent's foreground value is not the measured pair"
    );
    assert!(
        css.contains("#term-pty, #term-serial, #term-close"),
        "the terminal's five controls must not fall back to UA defaults"
    );
    let html = page(&facts(), None, "test-boot").into_string();
    assert!(
        html.contains("retried after 2 failed attempts"),
        "a recorded failure is named: {html}"
    );

    let mut first = facts();
    first.console_attempt = None;
    first.console_url = None;
    let html = page(&first, None, "test-boot").into_string();
    assert!(
        !html.contains("no failed attempt since this process started"),
        "an unlinked card does not print a row about a link that does not exist: {html}"
    );
    assert!(
        html.contains("In the console, create a one-time enrollment code"),
        "the card carries the instruction instead: {html}"
    );
    assert!(
        html.contains(r#"<span id="console-chip" class="chip muted">"#),
        "and the chip beside the title carries the state: {html}"
    );
    assert!(
        !html.contains("class=\"chip ok\" id=\"console-chip\""),
        "the chip must not be green when nothing was observed: {html}"
    );
}

/// One rule by its exact opening selector, out of the panel's own sheet.
pub(super) fn rule<'a>(css: &'a str, selector: &str) -> &'a str {
    let needle = format!("{selector} {{");
    let at = css
        .find(&needle)
        .unwrap_or_else(|| panic!("the sheet styles {selector}: {css}"));
    let open = at + needle.len() - 1;
    let close = css[open..].find('}').expect("the rule closes") + open;
    &css[at..=close]
}

/// Product-visible markup minus the hidden Copy diagnostics payload. The payload intentionally
/// keeps raw support facts, so a product-copy leak check must look at what a reader sees.
pub(super) fn visible_page(html: &str) -> String {
    let marker = r#"<pre id="diagnostics" hidden>"#;
    let (before, after) = html
        .split_once(marker)
        .unwrap_or_else(|| panic!("the diagnostics payload is in the page"));
    let (_, tail) = after.split_once("</pre>").expect("the payload closes");
    format!("{before}{tail}")
}

/// The forced-colors fallback block, by its media query.
fn forced_colors(css: &str) -> &str {
    let at = css
        .find("@media (forced-colors: active)")
        .expect("the sheet has a forced-colors fallback");
    let open = css[at..].find('{').expect("the media opens") + at;
    let close = css[open..].rfind('}').expect("the media closes") + open;
    &css[at..=close]
}

/// **THE PANEL'S FOCUS RING IS THE SAME VISIBLE ACCENT OUTLINE, NOT A 1.37:1 HALO.** The shipped
/// 2 px `--accent` outline measures 4.84:1 on the paper; a forced-colors session, which drops
/// shadows and sometimes the author's colours, keeps a `CanvasText` ring.
#[test]
fn the_panel_focus_ring_is_the_same_outline() {
    let focus = rule(COMPONENTS, ":focus-visible");
    assert!(
        focus.contains("outline: 2px solid var(--accent)") && focus.contains("outline-offset: 2px"),
        "the panel focuses with the accent outline: {focus}"
    );
    assert!(
        !focus.contains("outline: none"),
        "the panel does not hide the outline behind a halo: {focus}"
    );
    let forced = forced_colors(COMPONENTS);
    assert!(
        forced.contains("outline: 2px solid CanvasText"),
        "a forced-colors session keeps a visible ring: {forced}"
    );
}

/// The current Session's goal remains a badged claim in the document face, not an instruction.
#[test]
fn the_panel_goal_is_set_in_the_document_face() {
    let mut facts = facts();
    facts.sessions[0].goal = Some("ship the installer".to_owned());
    facts.sessions[0].goal_by = Some("token srm_7f".to_owned());
    let html = page(&facts, None, "test-boot").into_string();
    assert!(
        html.contains(r#"<p class="workspace-goal">"#),
        "the workspace draws the goal line: {html}"
    );
    assert!(html.contains("ship the installer"));
    let goal = rule(panel_workspace::WORKSPACE_COMPONENTS, ".workspace-goal");
    assert!(goal.contains("font-family:var(--font-serif)"));
}

/// **THE TERMINAL'S CANVAS IS THE SHEET, EVEN WITHOUT THE SHEET.** The page reads `--term-canvas`,
/// but a page rendered on its own must still be the device surface: the script's hard-coded fallbacks are the
/// light palette's values, not the previous warm palette.
#[test]
fn the_panel_terminal_canvas_is_the_sheet() {
    let js = include_str!("../../assets/panel-terminal.js");
    assert!(
        js.contains(r##"token("--term-canvas", token("--surface", "#ffffff"))"##),
        "the canvas falls back to the sheet: {js}"
    );
    assert!(
        !js.contains("#fbf9f4"),
        "the terminal's fallback canvas is not the previous warm paper: {js}"
    );
    for (token, value) in [
        ("--ink", "#22312c"),
        ("--accent", "#335f51"),
        ("--term-selection", "rgba(51,95,81,.18)"),
    ] {
        let read = format!(r#"token("{token}", "{value}")"#);
        assert!(
            js.contains(&read),
            "the {token} fallback is the the device surface value: {js}"
        );
    }
    assert!(
        js.contains("getComputedStyle(document.documentElement)"),
        "the theme still reads the page's tokens: {js}"
    );
    assert!(
        js.contains("getComputedStyle(document.body)"),
        "the S5 light/dark tokens live on body, not :root: {js}"
    );
    assert!(
        !js.contains("#a855f7") && !js.contains("#0891b2"),
        "the hardcoded sub-4.5 brights are gone: {js}"
    );
}

/// A failed poll or keystroke used to be retried/swallowed behind a "live" label forever.
/// The pane now stops after a bounded number of failures, states the reason, and offers Reconnect.
#[test]
fn the_panel_terminal_surfaces_connection_loss_and_offers_reconnect() {
    let js = include_str!("../../assets/panel-terminal.js");
    assert!(
        js.contains("disconnected: ${reason} · Reconnect to resume"),
        "a lost poll connection is stated, not hidden: {js}"
    );
    assert!(
        js.contains("keystroke not delivered: ${reason}"),
        "a failed write is surfaced instead of swallowed: {js}"
    );
    assert!(
        js.contains("const POLL_RETRY_LIMIT = 3"),
        "the poll retry is bounded: {js}"
    );
    assert!(
        js.contains("generation === loopGeneration"),
        "Reconnect replaces the old read loop: {js}"
    );
    assert!(
        js.contains(r#"document.getElementById("term-reconnect")"#),
        "the Reconnect control is wired: {js}"
    );
    assert!(
        js.contains("}, true).catch((error) => {"),
        "the write is checked for an HTTP error instead of being swallowed: {js}"
    );
}

/// P0: the light terminal used to paint the dark root palette on a forced-white canvas
/// (green 1.54:1). Every ANSI role is now an S5 body token with >=4.5:1 on that canvas,
/// and the four dead `.xterm-foreground-*` selectors became real `.xterm-fg-N` rules.
#[test]
fn light_terminal_ansi_is_aa_on_white_and_matches_xterm_classes() {
    let css = FINAL_S5;
    let light = css
        .split("body.local-workspace {")
        .nth(1)
        .expect("the light body scope")
        .split('}')
        .next()
        .unwrap();
    let value = |name: &str| -> String {
        light
            .split(';')
            .map(|decl| {
                let decl = decl.trim();
                if decl.starts_with("/*") {
                    decl.split("*/").last().unwrap_or("").trim()
                } else {
                    decl
                }
            })
            .find_map(|decl| {
                decl.strip_prefix(&format!("{name}:"))
                    .map(str::trim)
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| panic!("light S5 declares {name}: {light}"))
    };
    for (name, role) in [
        ("--ink", "black"),
        ("--term-red", "red"),
        ("--term-green", "green"),
        ("--term-yellow", "yellow"),
        ("--term-blue", "blue"),
        ("--term-magenta", "magenta"),
        ("--term-cyan", "cyan"),
        ("--muted", "white"),
        ("--term-bright-black", "bright black"),
        ("--term-bright-red", "bright red"),
        ("--term-bright-green", "bright green"),
        ("--term-bright-yellow", "bright yellow"),
        ("--term-bright-blue", "bright blue"),
        ("--term-bright-magenta", "bright magenta"),
        ("--term-bright-cyan", "bright cyan"),
        ("--term-bright-white", "bright white"),
    ] {
        let ratio = contrast_ratio(&value(name), "#ffffff");
        assert!(
            ratio >= 4.5,
            "{role} ({name}) must reach AA on the white canvas: {ratio:.2}:1"
        );
    }
    let faint = contrast_ratio(&value("--faint"), "#ffffff");
    assert!(
        faint >= 4.5,
        "the documented S5 faint adaptation must reach AA: {faint:.2}:1"
    );
    assert!(!css.contains("--faint:#8b8b90"), "the 3.39:1 faint is gone");
    assert!(
        css.contains("--term-magenta:#d2a8ff") && css.contains("--term-bright-cyan:#22d3ee"),
        "dark mode keeps its own AA palette"
    );
    for n in 1..=15 {
        assert!(
            css.contains(&format!(".final-live .xterm .xterm-fg-{n} {{")),
            "xterm's DOM renderer emits xterm-fg-{n}"
        );
    }
    assert!(
        !css.contains("xterm-foreground-"),
        "the selectors that matched nothing are removed"
    );
}

/// The 12px floor applies to every visible label, including the small mobile metadata that
/// used to be 9.5-11.5px. Truncation, not shrinking type, keeps the sticky header stable.
#[test]
fn final_panel_text_never_drops_below_12px() {
    let css = style_sheet();
    for selector in [
        ".final-machine-card .card-version",
        ".final-machine-card .card-scope",
        ".final-copy",
        ".final-pill",
        ".final-stat .label",
        ".final-detail .crumb",
        ".settings-row > summary .row-title small",
        ".final-mobile-summary .card-version",
        ".final-mobile-summary .card-scope",
        ".local-tabbar a",
    ] {
        let text = rule(&css, selector);
        assert!(
            text.contains("font-size:12px")
                || text.contains("font-size:12.5px")
                || text.contains("font-size:13px"),
            "{selector} must stay at or above the 12px floor: {text}"
        );
    }
    assert!(
        rule(&css, ".final-stat .value").contains("overflow-wrap:anywhere"),
        "long version/channel strings wrap instead of overflowing the mobile strip"
    );
}

/// Unique ids, resolvable anchors, a named stat group and non-duplicated SVG defs.
#[test]
fn final_panel_a11y_ids_anchors_and_groups_are_resolvable() {
    let html = page(&facts(), None, "test-boot").into_string();
    let id = "machine-copy-status";
    assert_eq!(
        html.matches(&format!("id=\"{id}\"")).count(),
        1,
        "{id} must appear exactly once"
    );
    assert!(
        !html.contains("id=\"sidebar-copy-status\""),
        "no sidebar copy status remains"
    );
    assert!(
        !html.contains("id=\"copy-status\""),
        "no duplicate copy status"
    );
    assert!(
        html.contains("role=\"group\" aria-label=\"Machine at a glance\""),
        "the stat strip has an accessible grouping"
    );
    assert!(
        html.contains("href=\"/panel?view=machine#machine-details\"")
            && html.contains("href=\"/panel?view=machine#updates\""),
        "both in-page links reach a view where their target is visible"
    );
    assert_eq!(
        html.matches("stroke=\"#e8590c\"").count(),
        1,
        "one painted brand mark (N3b): exactly one orange sun arc"
    );
    assert!(
        html.contains("stroke=\"currentColor\"") && !html.contains("summrise-sky"),
        "the inline brand mark is master A: currentColor S, no gradient tile"
    );
    assert_eq!(
        html.matches("summrise-sky-mobile").count(),
        0,
        "one painted brand mark: the duplicate mobile copy is gone"
    );
    assert!(
        html.contains("aria-hidden=\"true\" focusable=\"false\""),
        "the decorative brand mark is hidden from assistive tech"
    );
}

/// The keyboard contract lives in the assets: roving tabs, Escape/focus restore on the
/// mobile sheet, a hash handler that opens collapsed details, and scoped copy feedback.
#[test]
fn final_panel_keyboard_and_copy_feedback_follow_the_active_control() {
    let js = include_str!("../../assets/panel-workspace.js");
    for snippet in [
        "tab.tabIndex = 0",
        "event.key === \"Escape\"",
        "sheetTrigger.focus()",
        "sheetMaster.setAttribute(\"inert\", \"\")",
        "window.addEventListener(\"hashchange\", openHashTarget)",
    ] {
        assert!(
            js.contains(snippet),
            "the keyboard contract needs {snippet}"
        );
    }
    assert!(
        COPY_SCRIPT.contains("button.closest(\".local-sidebar, .machine-details\")"),
        "copy feedback resolves in the button's own view"
    );
}

/// Rendered current-page semantics belong to the nav the reader can actually see: the desktop
/// rail at wide widths and the bottom app bar on a phone. A closed disclosure is not a nav.
#[test]
fn the_rendered_current_marker_is_owned_by_the_visible_nav() {
    let js = include_str!("../../assets/panel-workspace.js");
    assert!(
        js.contains("document.querySelector(\"nav.local-tabbar\")"),
        "the runtime must be able to mark the visible phone app bar"
    );
    assert!(
        js.contains("removeAttribute(\"aria-current\")")
            && js.contains("setAttribute(\"aria-current\", \"page\")"),
        "the runtime moves the single page token to the rendered nav, clearing closed menu links"
    );
    assert!(
        js.contains("window.matchMedia(\"(max-width: 700px)\")"),
        "the owner follows the same breakpoint as the CSS nav surfaces"
    );
}

/// Write the panel for a screenshot pass, the way the console's own review renderer does.
///
/// Ignored by default — it writes files and exists to be looked at:
///   SUMMRISE_PANEL_DIR=/tmp/panel cargo test -p summrise-device --bin summrise-device \
///       -- --ignored render_panel_for_review
#[test]
#[ignore = "writes review pages; the CI step \"the device panel fits the window\" runs it by name with --ignored"]
fn render_panel_for_review() {
    let Some(dir) = std::env::var_os("SUMMRISE_PANEL_DIR") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("the review directory");
    std::fs::write(
        dir.join("panel.html"),
        page(&facts(), None, "test-boot").into_string(),
    )
    .expect("the panel is written");
    let mut empty = facts();
    empty.sessions.clear();
    empty.events.clear();
    empty.audit = Some(Vec::new());
    empty.state = None;
    std::fs::write(
        dir.join("panel-empty.html"),
        page(&empty, None, "test-boot").into_string(),
    )
    .expect("the empty panel is written");

    let mut fresh = facts();
    fresh.sessions.clear();
    fresh.events.clear();
    fresh.audit = Some(Vec::new());
    fresh.state = None;
    fresh.console_url = None;
    fresh.console_attempt = None;
    std::fs::write(
        dir.join("panel-fresh.html"),
        page(&fresh, None, "test-boot").into_string(),
    )
    .expect("the first-run panel is written");

    let mut working = facts();
    working.sessions[0].goal = Some("Ship the isolated workspace".to_owned());
    working.sessions[0].goal_by = Some("fixture author".to_owned());
    working.sessions[0].open_txn = Some("txn-working".to_owned());
    working.sessions[0].open_purpose = Some("Verify the rendered panel".to_owned());
    working.audit = Some(vec![
        json!({"id":1,"ts_ms":1_761_566_400_000u64,"event":"begin","tool":"terminal.create",
                "decision":"allow","transport":"panel","args":"session=session-1"}),
        json!({"id":1,"ts_ms":1_761_566_401_000u64,"event":"end","ok":true,
                "outcome":"opened","transport":"panel"}),
    ]);
    std::fs::write(
        dir.join("panel-workspace-working.html"),
        page(&working, Some("session-1"), "test-boot").into_string(),
    )
    .expect("the working Session workspace is written");

    let mut machine = facts();
    machine.sessions.clear();
    machine.txns.clear();
    machine.audit = Some(vec![
        json!({"id":2,"ts_ms":1_761_566_402_000u64,"event":"begin","tool":"runs.exec",
                "decision":"allow","transport":"loopback","args":"command=cargo test"}),
        json!({"id":2,"ts_ms":1_761_566_403_000u64,"event":"end","ok":true,
                "outcome":"exit status 0","transport":"loopback"}),
    ]);
    std::fs::write(
        dir.join("panel-workspace-machine.html"),
        page(&machine, Some("machine"), "test-boot").into_string(),
    )
    .expect("the Machine work workspace is written");

    let mut bounded = facts();
    bounded.sessions.clear();
    bounded.txns.clear();
    let long = "VeryLongWorkspaceSegment超长工作目录".repeat(12);
    bounded.data_dir = format!("/tmp/{long}/summrise");
    (bounded.token_file, bounded.token_command) = token_facts(&bounded.data_dir);
    bounded.console_url = Some(format!("https://console.example.test/{long}"));
    let mut lines = vec![json!({
        "id": 0,
        "ts_ms": 1_761_566_400_000u64 - 60_000,
        "event": "begin",
        "tool": "host.facts",
        "decision": "allow",
        "transport": "loopback"
    })];
    for index in 0..100u64 {
        let at = 1_761_566_400_000u64 + index * 60_000;
        let tool = if index % 2 == 0 {
            "host.facts"
        } else {
            "runs.exec"
        };
        lines.push(json!({
            "id": index + 1,
            "ts_ms": at,
            "event": "begin",
            "tool": tool,
            "decision": "allow",
            "args": if tool == "runs.exec" { format!("command={long}") } else { String::new() },
            "transport": if index % 3 == 0 { "console" } else { "loopback" }
        }));
        lines.push(json!({
            "id": index + 1,
            "ts_ms": at + 1_000,
            "event": "end",
            "ok": index % 17 != 0,
            "error_kind": if index % 17 == 0 { Some("refused") } else { None },
            "transport": if index % 3 == 0 { "console" } else { "loopback" }
        }));
    }
    bounded.events = lines[lines.len() - 10..].to_vec();
    bounded.audit = Some(lines[lines.len() - TIMELINE_LINES..].to_vec());
    bounded.audit_truncated = true;
    std::fs::write(
        dir.join("panel-workspace-bounded-long.html"),
        page(&bounded, Some("machine"), "test-boot").into_string(),
    )
    .expect("the bounded long workspace is written");
}

#[test]
fn the_page_renders_every_section_from_the_facts() {
    let html = page(&facts(), None, "test-boot").into_string();

    for fact in [
        "Connect a client",
        "Terminal",
        "Build",
        "Console",
        "Open console",
        "Diagnostics",
        "Updates",
        "AI activity",
        "Live view",
        "Machine details",
        "Open serial…",
        "Browser",
        "Files",
        "Check for updates now",
        "idle",
        "never",
        "id=\"state\"",
        "Recent events",
        "canary",
        "v2.0.3",
        "http://127.0.0.1:18080/mcp",
        "/var/lib/summrise/token",
        "cat &quot;/var/lib/summrise/token&quot;",
        "The path below is where it reads the token",
        "verified",
        "retried after 2 failed attempts",
        "the tunnel was down",
        "pty",
        "bash",
        "session-1",
    ] {
        assert!(
            html.contains(fact),
            "{fact:?} is missing from the page: {html}"
        );
    }
    assert!(
        html.contains(&format!(
            r#"<meta name="summrise-panel" content="{}">"#,
            "a".repeat(64)
        )),
        "the script and the form read this boot's token from the meta tag"
    );
    assert!(
        html.contains(r#"<pre id="diagnostics" hidden>"#),
        "the diagnostics text is rendered by the server and only copied by the browser"
    );
    assert!(
        html.contains(r#"<script src="/panel/panel-workspace.js"></script>"#)
            && !html.contains(r#"<script src="/panel/xterm.js"></script>"#),
        "Overview loads the workspace client but never the xterm parse at DCL"
    );
    assert!(
        page_with_view(&facts(), None, Some("live"), "test-boot")
            .into_string()
            .contains(r#"<script src="/panel/xterm.js"></script>"#),
        "the Terminal view loads xterm on its own page"
    );
    assert!(html.contains(r#"action="/panel/enroll""#));
    assert!(html.contains(r#"name="panel_token""#));
    let live_html = page_with_view(&facts(), None, Some("live"), "test-boot").into_string();
    assert!(live_html.contains("/panel/panel-terminal.js"));
    assert!(html.contains(r#"<script src="/panel/panel-workspace.js"></script>"#));
    assert!(live_html.contains("/panel/xterm.js"));
    assert!(live_html.contains("/panel/addon-fit.js"));
    assert!(
        html.contains(r#"id="no-events" hidden"#),
        "a recorded event hides the empty-state line"
    );
    assert!(
        html.contains(summrise_ui::TOKENS),
        "the page renders the shared tokens, so its palette is the console's"
    );
    assert!(
        html.contains(r#"<header class="topbar local-topbar final-head">"#)
            && html.contains(r#"class="ops-status" aria-label="Machine status""#),
        "the page shell is the console's: a top bar and one status strip"
    );
    assert!(
        html.contains("Machine · Runtime")
            && html.contains("Machine details")
            && !html.contains(r#"class="statusbar""#)
            && !html.contains(r#"class="side""#),
        "one status strip owns the facts; there is no duplicate footer line"
    );
    // R10-365: version appears exactly once, in the Overview version tile — never in a sidebar,
    // mobile summary, footer or duplicate Machine build row.
    assert_eq!(
        html.matches("v2.0.3").count(),
        1,
        "the version string is stated exactly once"
    );
    assert!(
        html.contains("&lt;contents of /var/lib/summrise/token&gt;"),
        "the config block shows the placeholder where the token goes"
    );
}

#[test]
fn the_status_strip_labels_a_dev_build_instead_of_borrowing_a_channel() {
    let mut dev = facts();
    dev.sha256.clear();
    dev.version = "0.1.0".to_owned();
    dev.channel = "stable".to_owned();
    let html = page(&dev, None, "test-boot").into_string();
    assert!(
        html.contains("v0.1.0") && html.contains("dev build · unsigned checkout"),
        "the version tile and the unsigned-channel row tell one truthful story: {html}"
    );
    assert!(
        html.contains("unverified"),
        "an unsigned checkout states it has no verified digest"
    );
    assert!(
        !html.contains("v0.1.0 · Stable") && !html.contains(">stable</dd>"),
        "a dev binary is never presented as a signed Stable release"
    );
}

#[test]
fn the_workspace_shell_anchors_the_status_strip_at_the_viewport_bottom() {
    let css = style_sheet();
    let column = rule(&css, ".local-workspace-body");
    assert!(column.contains("min-height:100vh"), "{column}");
    assert!(column.contains("flex-direction:column"), "{column}");
    let main = rule(&css, ".local-workspace main");
    assert!(
        main.contains("flex:1 0 auto"),
        "main grows so the footer falls: {main}"
    );
    let bar = rule(&css, ".statusbar");
    assert!(bar.contains("min-height:40px"), "{bar}");
    assert!(bar.contains("border-top:1px solid var(--line)"), "{bar}");
    assert!(bar.contains("env(safe-area-inset-bottom"), "{bar}");
    assert!(
        css.contains(".statusbar { min-height: calc(112px + env(safe-area-inset-bottom, 0px));"),
        "the mobile fixed action gets its own row below the status text"
    );
    assert!(
        css.contains("body.local-workspace { display:flex; flex-direction:column; height:100vh; }"),
        "on mobile the menu and the column share one viewport-height flex parent"
    );
    assert!(
        css.contains(".local-workspace-body { flex:1 1 auto; min-height:0; overflow:auto; }"),
        "the mobile column shrinks to the viewport and scrolls inside itself"
    );
    assert!(
        css.contains(".statusbar { position:sticky; bottom:0; z-index:10; }"),
        "the status strip stays pinned while the column scrolls"
    );
}

#[test]
fn the_phone_has_one_bottom_app_bar_and_a_scroll_area_that_clears_it() {
    let css = style_sheet();
    assert_eq!(
        css.split(FINAL_PHONE_APP_BAR).count(),
        2,
        "the phone fix is in the sheet exactly once"
    );
    assert_eq!(
        css.split(FINAL_PHONE_APP_BAR).nth(1),
        Some(""),
        "the phone fix is the last cascade layer"
    );
    let phone = FINAL_PHONE_APP_BAR;
    assert!(
        phone.contains("@media (max-width:700px) {"),
        "the fix is phone-only, so the 1280 layout is unchanged: {phone}"
    );
    assert!(
        rule(phone, ".statusbar").contains("display:none"),
        "the redundant strip is hidden, leaving one bottom app bar"
    );
    assert!(
        rule(phone, ".local-tabbar a .tab-icon").contains("display:none"),
        "the single-letter decoration is gone; the label is the name"
    );
    let bar = rule(phone, ".local-tabbar");
    assert!(
        bar.contains("order:2") && bar.contains("position:static"),
        "the bar is a flex child at the viewport bottom, never an overlay: {bar}"
    );
    assert!(
        bar.contains("env(safe-area-inset-bottom,0px)"),
        "the bar carries its own safe area: {bar}"
    );
    assert!(
        rule(phone, ".local-workspace-body").contains("order:1"),
        "the scrolling column precedes the bar in the flex flow"
    );
    assert!(
        rule(phone, ".local-workspace main")
            .contains("padding-bottom:calc(72px + env(safe-area-inset-bottom,0px))"),
        "the last card clears the in-flow bar with a full bar-height of room"
    );
    assert!(
        rule(phone, ".local-workspace-body")
            .contains("scroll-padding-bottom:calc(80px + env(safe-area-inset-bottom,0px))"),
        "an in-column jump lands above the bar, not under it"
    );
    assert!(
        rule(phone, ".final-mobile-summary").contains("padding:4px 16px"),
        "the summary is compact so the CTA clears the bar at 778px too"
    );
    assert!(
        rule(phone, ".local-mobile-menu > summary::after").contains("margin-right:8px"),
        "the menu chevron stays inside its gutter"
    );
    // The duplicate footer status line is gone: one strip in Overview owns the status, and
    // Machine details opens from the top bar on every breakpoint.
    let html = page(&facts(), None, "test-boot").into_string();
    assert!(
        html.contains(r#"class="ops-status" aria-label="Machine status""#)
            && !html.contains(r#"<footer class="statusbar">"#)
            && html.contains("Machine details"),
        "one status strip, no duplicate footer line"
    );
}

/// The filled CTA keeps desktop density, but the same control must clear the 40px touch floor
/// once it is reachable by finger. The phone layer comes last AND repeats the scoped selector,
/// otherwise `.local-workspace .final-btn` (higher specificity than `.final-btn`) keeps winning.
#[test]
fn final_buttons_keep_desktop_density_and_clear_the_phone_touch_floor() {
    let desktop = rule(FINAL_S5, ".final-btn, .local-workspace .final-btn");
    assert!(
        desktop.contains("min-height:32px"),
        "desktop keeps the compact 32px CTA: {desktop}"
    );
    assert!(
        desktop.contains("background:var(--ink)") && desktop.contains("color:var(--panel)"),
        "the phone override must not repaint the S5 ink primary button: {desktop}"
    );
    assert!(
        FINAL_PHONE_APP_BAR.contains("@media (max-width:700px)"),
        "the touch floor is phone-only"
    );
    let phone = rule(
            FINAL_PHONE_APP_BAR,
            ".final-btn, .local-workspace .final-btn, .ops-mode, .local-mobile-menu nav a, .workspace-session-form button",
        );
    assert!(
        phone.contains("min-height:44px"),
        "the scoped selector must beat the 32px base rule: {phone}"
    );
}

/// A closed mobile menu must not leave its two route links laid out under the sticky page
/// header. Chromium keeps a closed `<details>` child's box, so those 358x32 links read as
/// visible-but-occluded to hit testing; hiding the nav until `open` removes the phantom
/// targets without touching the desktop menu or the menu's markup.
#[test]
fn the_closed_mobile_menu_hides_its_route_links_from_hit_testing() {
    let selector = ".local-mobile-menu:not([open]) > nav";
    assert_eq!(
        style_sheet().matches(selector).count(),
        1,
        "the closed-menu rule is in the sheet exactly once"
    );
    assert!(
        rule(FINAL_PHONE_APP_BAR, selector).contains("display:none"),
        "the closed menu's nav is not a phantom hit target under the sticky header"
    );
    assert!(
        FINAL_PHONE_APP_BAR.contains("@media (max-width:700px)"),
        "the fix is phone-only, so 1280 keeps its desktop layout"
    );
    let html = page(&facts(), None, "test-boot").into_string();
    assert!(
        html.contains(r#"<details class="local-mobile-menu""#),
        "the disclosure markup stays; opening it still shows both links"
    );
}

/// The Updates card's two moments are the LAST ones, not a current target: `to` is the target of
/// the last applied update, which can be older than the build above it. The labels say so, the
/// last check the state actually carries is drawn, and both moments are local with the exact UTC
/// instant in the title (the workspace clock is local too).
#[test]
fn the_updates_card_labels_the_last_result_and_shows_the_last_check_locally() {
    let check_at = Local
        .with_ymd_and_hms(2026, 11, 6, 17, 26, 2)
        .single()
        .expect("a real local time")
        .timestamp_millis() as u64;
    let result_at = Local
        .with_ymd_and_hms(2026, 11, 4, 19, 11, 5)
        .single()
        .expect("a real local time")
        .timestamp_millis() as u64;
    let mut facts = facts();
    facts.state = Some(json!({
        "schema": 1,
        "update": {
            "phase": "idle",
            "to": "0.3.273",
            "outcome": "applied",
            "lastResultAtMs": result_at,
            "lastCheck": { "atMs": check_at, "trigger": "channel" }
        }
    }));

    let html = page(&facts, None, "test-boot").into_string();
    let card = html
        .split(r#"<dl id="updates">"#)
        .nth(1)
        .and_then(|rest| rest.split("</dl>").next())
        .expect("the Updates card is on the page");

    assert!(card.contains("<dt>Last target</dt>"), "{card}");
    assert!(card.contains("<dt>Last outcome</dt>"), "{card}");
    assert!(card.contains("<dt>Last check</dt>"), "{card}");
    assert!(
        !card.contains("<dt>Target</dt>"),
        "the applied target is never a current target: {card}"
    );
    assert!(card.contains("<dd>0.3.273</dd>"), "{card}");
    assert!(card.contains("<dd>applied</dd>"), "{card}");
    assert!(card.contains("2026-11-04 19:11:05"), "{card}");
    assert!(card.contains("2026-11-06 17:26:02"), "{card}");
    assert!(
        card.contains(&format!(
            r#"title="{}""#,
            crate::store::format_utc(check_at / 1_000)
        )),
        "the exact instant is in the last check's title: {card}"
    );
    assert!(
        card.contains(&format!(
            r#"title="{}""#,
            crate::store::format_utc(result_at / 1_000)
        )),
        "the exact instant is in the last result's title: {card}"
    );
}

/// A state document written before `lastCheck` existed has no check to show; the card says it
/// was not recorded rather than inventing "never" or a time.
#[test]
fn the_updates_card_says_the_last_check_was_not_recorded() {
    let html = page(&facts(), None, "test-boot").into_string();
    let card = html
        .split(r#"<dl id="updates">"#)
        .nth(1)
        .and_then(|rest| rest.split("</dl>").next())
        .expect("the Updates card is on the page");

    assert!(card.contains("<dt>Last check</dt>"), "{card}");
    assert!(card.contains("not recorded"), "{card}");
}

#[test]
fn a_tool_end_row_joins_its_call_instead_of_printing_end() {
    let html = page(&facts(), None, "test-boot").into_string();

    assert!(html.contains("terminal.create"));
    assert!(
        html.contains(r#"<span class="kind"> ok</span>"#),
        "the outcome is the call's own row: {html}"
    );
    assert!(!html.contains(">end<"), "the raw end row is not printed");
}

/// Local noon on a fixed day, in whatever timezone the test host has. The panel groups by the
/// same local calendar, so the fixture's days stay the days under any `TZ`.
fn local_noon(year: i32, month: u32, day: u32) -> u64 {
    let date = chrono::NaiveDate::from_ymd_opt(year, month, day).expect("a real day");
    let noon = date.and_hms_opt(12, 0, 0).expect("a real time");
    Local
        .from_local_datetime(&noon)
        .earliest()
        .expect("noon exists on this host")
        .timestamp_millis() as u64
}

fn begin(id: u64, at: u64, tool: &str, transport: &str) -> serde_json::Value {
    json!({
        "id": id,
        "ts_ms": at,
        "event": "begin",
        "tool": tool,
        "decision": "allow",
        "transport": transport
    })
}

fn end(id: u64, at: u64, ok: bool, error_kind: Option<&str>, transport: &str) -> serde_json::Value {
    json!({
        "id": id,
        "ts_ms": at,
        "event": "end",
        "ok": ok,
        "error_kind": error_kind,
        "transport": transport
    })
}

/// `count` calls on one local day, newest first, one `begin`/`end` pair each.
fn calls_on_one_day(count: usize, noon: u64) -> Vec<serde_json::Value> {
    let mut audit = Vec::with_capacity(count * 2);
    for index in 0..count as u64 {
        let at = noon + index * 60_000;
        audit.push(begin(index + 1, at, &format!("tool-{index:02}"), "console"));
        audit.push(end(index + 1, at + 1_000, true, None, "console"));
    }
    audit
}

#[test]
fn the_panel_has_no_theme_control() {
    let html = page(&facts(), None, "test-boot").into_string();
    assert!(
        !html.contains(r#"id="theme""#),
        "the panel offers no theme toggle"
    );
    assert!(
        !html.contains("summrise-theme"),
        "the panel stores no theme choice"
    );
    assert!(
        !html.contains("data-theme"),
        "the panel declares no theme attribute"
    );
}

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

/// V2 is a token override, not a second stylesheet: it must be the last thing in the cascade and
/// must keep the shared sheet's reduced-motion escape hatch. The blue alternative is documented
/// as a token swap, so changing the accent never means editing component rules.
#[test]
fn the_v2_tokens_are_the_last_word_in_the_sheet() {
    let css = style_sheet();
    assert!(
        css.contains(MACOS_V2_LAYOUT)
            && css.find(MACOS_V2_LAYOUT).unwrap() < css.find(FINAL_S5).unwrap(),
        "the final S5 layer is the last rule set in the sheet"
    );
    let v2_at = css.find(MACOS_V2).expect("the visual override is present");
    let layout_at = css
        .find(MACOS_V2_LAYOUT)
        .expect("the layout override is present");
    assert!(
        v2_at < layout_at,
        "layout follows the V2 tokens in the cascade"
    );
    assert_eq!(css.matches(MACOS_V2).count(), 1, "V2 is injected once");
    assert_eq!(
        css.matches(MACOS_V2_LAYOUT).count(),
        1,
        "the layout is injected once"
    );
    assert!(css.contains("@media (prefers-reduced-motion:reduce)"));
    for token in [
        "-apple-system,BlinkMacSystemFont,\"SF Pro Text\",\"Segoe UI Variable\",system-ui",
        "--fs-base:13px",
        "--lh-body:1.38",
        "--accent:#b4451f",
        "--faint:#6f6f74",
        "--dur-interaction:150ms",
        "#0062cc",
    ] {
        assert!(MACOS_V2.contains(token), "{token} is the V2 language");
    }
}

/// The measured pairs behind the visual language: a frosted 232px rail with a warm selection,
/// 10px cards with a double shadow, 26px segmented cells, a recessed dark terminal with an icon
/// empty state, semantic outcome chips, and a dark token swap. The narrow strip is one row and
/// the AI activity stays above Live view in DOM order — no `order` reversal to desync reading.
#[test]
fn the_v2_shell_and_dark_tokens_keep_their_measured_pairs() {
    for pair in [
        "grid-template-columns:232px minmax(0,1fr)",
        "backdrop-filter:saturate(180%) blur(20px)",
        "--sidebar-selected:#f4e6df",
        "border-radius:10px; background:var(--panel); box-shadow:var(--shadow)",
        "--shadow:0 1px 2px rgba(0,0,0,.05),0 8px 18px -12px rgba(0,0,0,.10)",
        "min-height:var(--control-h)",
        "--term-canvas:#1e1f22",
        "--term-ink:#d4d4d4",
        "term-empty-label::before",
        "--ok-soft:#e7f5ec",
        "--warn-soft:#fdf3e0",
        "--danger-soft:#fdecea",
        "@media (prefers-color-scheme: dark)",
        "--accent:#ff9d73",
        "--faint:#98989f",
        "--term-canvas:#161618",
        "position:sticky; top:0",
        "flex-wrap:nowrap; overflow-x:auto",
        "height:190px !important",
        ".hero h1 { margin-top:3px; font-size:23px; }",
    ] {
        assert!(MACOS_V2.contains(pair), "{pair} is in the V2 language");
    }
    assert!(
        !MACOS_V2.contains("height:230px"),
        "the empty terminal is no longer 230px tall"
    );
    assert!(
        !MACOS_V2.contains("order:-1"),
        "visual order never diverges from the DOM"
    );
    let html = page(&facts(), Some("machine"), "test-boot").into_string();
    for hook in [
        "id=\"workspace-events\"",
        "id=\"workspace-event-list\"",
        "id=\"live-tabs\"",
        "role=\"tablist\"",
        "id=\"term-host\"",
        "class=\"term-empty\"",
        "id=\"follow-current\"",
        "aria-live=\"polite\"",
    ] {
        assert!(
            html.contains(hook),
            "{hook} is preserved for the browser script"
        );
    }
    let activity = html.find("id=\"workspace-events\"").expect("activity pane");
    let live = html.find("aria-label=\"Live view\"").expect("live pane");
    assert!(
        activity < live,
        "AI activity precedes Live view in the document"
    );
}

/// WCAG 2.1 relative luminance and contrast ratio for two opaque sRGB hex colours.
pub(super) fn contrast_ratio(foreground: &str, background: &str) -> f64 {
    fn luminance(color: &str) -> f64 {
        let hex = if color.len() == 4 && color.starts_with('#') {
            format!(
                "#{0}{0}{1}{1}{2}{2}",
                &color[1..2],
                &color[2..3],
                &color[3..4]
            )
        } else {
            color.to_owned()
        };
        assert!(
            hex.starts_with('#') && hex.len() == 7,
            "opaque hex colour: {hex}"
        );
        let channel = |at: usize| {
            let value = u8::from_str_radix(&hex[at..at + 2], 16).expect("hex byte") as f64 / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(1) + 0.7152 * channel(3) + 0.0722 * channel(5)
    }
    let (fg, bg) = (luminance(foreground), luminance(background));
    (fg.max(bg) + 0.05) / (fg.min(bg) + 0.05)
}

/// The dark scheme's `:root`, found after the light one in the same sheet.
fn dark_root(css: &str) -> &str {
    let at = css
        .find("@media (prefers-color-scheme: dark)")
        .expect("the sheet swaps tokens for dark mode");
    let open = css[at..].find(":root {").expect("the dark root") + at;
    let close = css[open..].find('}').expect("the dark root closes") + open;
    &css[open..=close]
}

fn token<'a>(root: &'a str, name: &str) -> &'a str {
    root.split(';')
        .find_map(|decl| decl.trim().strip_prefix(&format!("{name}:")).map(str::trim))
        .unwrap_or_else(|| panic!("{root} declares {name}"))
}

/// The 390px browser gate measures every visible text and control: metadata starts at 12px,
/// key text at 13px, controls at 32px, and text at 4.5:1. V2's compact rhythm shipped 11px
/// metadata, 12px key text, 26-30px controls, muted tabs at 4.26:1 on the segmented track,
/// and a zero-sized navigation icon that broke DOM measurement. Keep the compact design while
/// meeting those floors instead of relaxing the gate.
#[test]
fn v2_compact_rhythm_still_meets_text_control_and_contrast_floors() {
    let light = rule(MACOS_V2, ":root");
    assert_eq!(token(light, "--control-h"), "32px");
    let muted = token(light, "--muted");
    let track = token(light, "--segment-track");
    let ratio = contrast_ratio(muted, track);
    assert!(
            ratio >= 4.5,
            "unselected live tabs must reach 4.5:1 on the segmented track: {muted} on {track} = {ratio:.2}"
        );
    for rule_text in MACOS_V2.split('}') {
        // The aria-hidden nav glyph is decoration: the browser helper skips it by design.
        if rule_text.contains(".local-nav-icon") {
            continue;
        }
        for declaration in rule_text.split(';') {
            let declaration = declaration.trim();
            if let Some(size) = declaration.strip_prefix("font-size:") {
                assert!(
                    size != "0" && !size.starts_with("11px") && !size.starts_with("11.5px"),
                    "V2 hid text with a sub-12px font: {declaration}"
                );
            }
            if let Some(height) = declaration.strip_prefix("min-height:") {
                assert!(
                    !["26px", "28px", "30px"].contains(&height),
                    "V2 control below the 32px touch floor: {declaration}"
                );
            }
        }
    }
    assert!(
        !MACOS_V2.contains(".workspace-activity .workspace-session-form label { display:none; }"),
        "the Activity filter label must stay visible so the select keeps its accessible name"
    );
    assert!(
        rule(MACOS_V2, ".workspace-counts-caption").contains("font-size:13px"),
        "the bounded-window caption is key text, not 12px metadata"
    );
}

/// The dark unselected live-tab label was `#a1a1a6` on `--panel-2 #3a3a3c` = 4.41:1, below AA
/// for 13px text. `--muted` is now `#a8a8ad`: 4.79:1 on `--panel-2`, and it clears AA on the
/// other dark surfaces it paints on too.
#[test]
fn dark_muted_text_clears_aa_on_every_recessed_surface() {
    let dark = dark_root(MACOS_V2);
    let muted = token(dark, "--muted");
    assert_eq!(muted, "#a8a8ad", "the documented dark muted value");
    for surface in ["--panel", "--panel-2", "--panel-3"] {
        let bg = token(dark, surface);
        let ratio = contrast_ratio(muted, bg);
        assert!(
            ratio >= 4.5,
            "--muted {muted} on {surface} {bg} = {ratio:.2}:1, below the AA floor"
        );
    }
    // The workspace sheet paints the unselected tab label: muted text on the panel-2 track.
    let track = rule(panel_workspace::WORKSPACE_COMPONENTS, "#live-tabs");
    assert!(
        track.contains("background:var(--panel-2)"),
        "the tab track is panel-2"
    );
    let tab = rule(panel_workspace::WORKSPACE_COMPONENTS, ".live-tab");
    assert!(
        tab.contains("color:var(--muted)"),
        "the unselected tab label is muted"
    );
    // FINAL_S5 is appended last and re-declares the dark palette on body.local-workspace, so
    // that scope must carry the same value or the cascade would restore the failing pair.
    let dark_s5 = FINAL_S5
        .split("@media (prefers-color-scheme: dark)")
        .nth(1)
        .expect("the S5 sheet restores dark tokens");
    assert_eq!(
        token(rule(dark_s5, "body.local-workspace"), "--muted"),
        muted
    );
}

/// **THE DARK CTA WAS WHITE ON #ff9d73 — 2.03:1, AN AA FAILURE.** Every filled accent button
/// takes its text from `--accent-fg`, which is dark ink in dark mode and white in light.
#[test]
fn filled_accent_buttons_meet_aa_contrast_in_both_schemes() {
    let (light, dark) = (rule(MACOS_V2, ":root"), dark_root(MACOS_V2));
    for (root, solid, fg) in [(light, "#b4451f", "#fff"), (dark, "#ff9d73", "#2c2c2e")] {
        assert_eq!(token(root, "--accent-solid"), solid);
        assert_eq!(token(root, "--accent-fg"), fg);
        let ratio = contrast_ratio(fg, solid);
        assert!(
            ratio >= 4.5,
            "{fg} on {solid} measures {ratio:.2}:1, below the AA 4.5:1 floor"
        );
    }
    for (root, hover) in [(light, "#9b3a18"), (dark, "#ffb28e")] {
        let fg = token(root, "--accent-fg");
        assert_eq!(token(root, "--accent-hover"), hover);
        assert!(
            contrast_ratio(fg, hover) >= 4.5,
            "the hover fill {hover} with {fg} must stay AA"
        );
    }
    for css in [COMPONENTS, MACOS_V2, panel_workspace::WORKSPACE_COMPONENTS] {
        for group in css.split('}') {
            if group.contains("background: var(--accent-solid)")
                || group.contains("background:var(--accent-solid)")
                || group.contains("background: var(--accent-hover)")
                || group.contains("background:var(--accent-hover)")
            {
                assert!(
                    !group.contains("color:#fff")
                        && !group.contains("color: #fff")
                        && !group.contains("color:white"),
                    "no filled accent button hard-codes white text: {group}"
                );
            }
        }
    }
    for filled in [
        rule(COMPONENTS, ".button.primary, form button, .btn-primary"),
        rule(MACOS_V2, ".button.primary"),
        rule(
            panel_workspace::WORKSPACE_COMPONENTS,
            ".workspace-session-form button",
        ),
        rule(panel_workspace::WORKSPACE_COMPONENTS, "#browser-navigate"),
        rule(panel_workspace::WORKSPACE_COMPONENTS, "#files-retry"),
    ] {
        assert!(
            filled.contains("var(--accent-fg)"),
            "every filled accent button reads --accent-fg: {filled}"
        );
    }
}

/// The shipped layout is the evidence's Desktop B + Mobile M2 recommendation, not the mock's
/// split rail. It keeps one vertical flow, a compact mobile hero, one scrollable tab row and a
/// thumb-reachable primary action that never covers the last card or clips an explanation.
#[test]
fn the_recommended_layout_is_desktop_b_and_mobile_m2() {
    for rule in [
        "@media (min-width:901px)",
        "max-width:1440px",
        "grid-template-columns:minmax(0,1fr)",
        "grid-column:2; grid-row:1",
        "grid-column:1; grid-row:3",
        "grid-column:2; grid-row:3",
        "grid-column:2; grid-row:4",
        "grid-column:1 / -1; grid-row:5",
        "height:180px !important",
        "@media (max-width:640px)",
        "font-size:20px",
        "order:1; display:flex; flex-direction:column",
        "order:2;",
        "flex-wrap:nowrap; gap:2px",
        "overflow-x:auto",
        "height:112px !important",
        "position:fixed;left:0;right:0;bottom:0",
        "padding:12px 16px 84px",
        "env(safe-area-inset-bottom)",
        "scroll-padding-bottom:84px",
        "scroll-margin-bottom:84px",
    ] {
        assert!(
            MACOS_V2_LAYOUT.contains(rule),
            "{rule} is the recommended layout: {MACOS_V2_LAYOUT}"
        );
    }
    assert!(
        !MACOS_V2_LAYOUT.contains("grid-row:6"),
        "the desktop activity rows end at 5; no empty row 3 band"
    );
    assert!(
        !MACOS_V2_LAYOUT.contains("text-overflow:ellipsis"),
        "no explanation is clipped away; the hint wraps"
    );
    assert!(
        !MACOS_V2_LAYOUT.contains("workspace-session-summary { display:none"),
        "a session summary is restyled, never hidden"
    );
    assert!(
        MACOS_V2_LAYOUT.contains(
            ".workspace-activity > p.hint, .workspace-activity > .workspace-session-summary p"
        ),
        "both repaired machine-work and real session summaries are laid out"
    );
    let html = page(&facts(), Some("machine"), "test-boot").into_string();
    for hook in [
        "id=\"session-end\"",
        "class=\"workspace-counts\"",
        "id=\"enroll-form\"",
    ] {
        assert!(html.contains(hook), "{hook} survives the layout change");
    }
}

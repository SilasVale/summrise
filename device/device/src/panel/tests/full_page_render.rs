use super::*;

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

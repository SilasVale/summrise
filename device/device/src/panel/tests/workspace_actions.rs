use super::*;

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

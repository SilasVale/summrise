//! The page shell: header, counts, palette, view script and the S5 layer.

use super::*;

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

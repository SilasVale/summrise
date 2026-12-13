use super::*;
use crate::console::RetryNote;
use serde_json::json;

mod activity_helpers;
mod css_helpers;
mod design_tokens;
mod final_a11y;
mod full_page_render;
mod goal_face;
mod layout_phone;
mod navigation_forms;
mod primary_action;
mod terminal;
mod updates_card;
mod v2_tokens;
mod workspace;
mod workspace_actions;
mod workspace_page;

pub(crate) use activity_helpers::{begin, calls_on_one_day, end, local_noon};
pub(super) use css_helpers::{rule, visible_page};
pub(super) use v2_tokens::contrast_ratio;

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

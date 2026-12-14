//! The closed presentation vocabularies: the typed-card switch and the E1-E7 empty states.

use maud::{html, Markup};

/// The one renderer switch: a recorded tool collapsed into the closed 10-value `ui_card` set
/// (AI Ops UI §11.3). This is a presentation hint derived from an already-recorded tool name; it
/// never invents a second event union or a new field on the canonical projection.
pub(crate) fn ui_card(tool: &str) -> &'static str {
    if tool.starts_with("browser.") {
        "browser"
    } else if tool.starts_with("terminal.") {
        "terminal"
    } else if tool.starts_with("files.") {
        "file_op"
    } else if tool.starts_with("runs.") {
        "release_ci"
    } else if tool.contains("screenshot") || tool.contains("capture") {
        "screenshot"
    } else if tool.contains("decision") || tool.contains("approval") {
        "approval"
    } else if tool.contains("screen") {
        "screen_op"
    } else if tool.contains("diff") {
        "file_diff"
    } else {
        "agent_step"
    }
}

/// The closed empty-key set from AI Ops UI §6: exactly seven keys, each one hairline glyph, one
/// sentence (≤2 lines) and one action. No eighth key, no decorative grey dot, no near-synonym.
pub(crate) const EMPTY_STATE_KEYS: [&str; 7] = ["E1", "E2", "E3", "E4", "E5", "E6", "E7"];

pub(crate) fn empty_state_copy(key: &str) -> &'static str {
    match key {
        "E1" => "No call has been recorded on this machine yet.",
        "E2" => "Only steps the machine reported itself. No calls through the console were recorded in this window.",
        "E3" => "The activity record could not be read. Nothing is shown until it is available.",
        "E4" => "Showing newest 200 records · older not retained",
        "E5" => "No steps match these filters.",
        "E6" => "No managed Chrome pack on this machine. Install the pack to see a live viewport.",
        "E7" => "No live session on this machine. Open a pty or serial session to start.",
        _ => "No call has been recorded on this machine yet.",
    }
}

pub(crate) fn empty_state_action(key: &str) -> &'static str {
    match key {
        "E1" => "Open Activity",
        "E2" => "Show reported only",
        "E3" => "Retry",
        "E4" => "Open full audit",
        "E5" => "Clear filters",
        "E6" => "How to install",
        "E7" => "New session",
        _ => "Open Activity",
    }
}

/// One empty state as markup. `data-empty-key` makes the closed set machine-checkable in the
/// rendered gate; the copy and its single action come only from the two tables above.
pub(crate) fn empty_state(key: &str, href: &str) -> Markup {
    debug_assert!(
        EMPTY_STATE_KEYS.contains(&key),
        "the empty key must be one of E1–E7"
    );
    html! {
        div class="ops-empty" data-empty-key=(key) role="status" {
            p { (empty_state_copy(key)) }
            a class="final-btn" href=(href) { (empty_state_action(key)) }
        }
    }
}

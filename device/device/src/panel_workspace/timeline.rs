//! The workspace's Overview timeline and artifacts pane: the recent-calls list and the
//! artifact-kind links that name recorded payloads without inlining them.

use maud::{html, Markup};

use super::{empty_state, ui_card, WorkspaceView};

/// The Overview landing's recent Timeline: real rows from the same projection the Activity preset
/// uses, with the closed card vocabulary and one honest empty sentence. There is no second CTA and
/// no session filter here — the "Activity · all cards" chip is the single entry to the full feed.
pub(crate) fn recent_timeline(view: &WorkspaceView, limit: usize) -> Markup {
    if view.audit_unreadable {
        return empty_state("E3", "/panel?view=overview");
    }
    if view.events.is_empty() {
        // One honest sentence, no second CTA: Overview's "What's running now" already owns the
        // device-wide empty sentence and its single Terminal action.
        return html! { p class="timeline-empty hint" { "No recent calls to show yet." } };
    }
    html! {
        ol class="timeline-recent" aria-label="Recent calls" {
            @for event in view.events.iter().take(limit) {
                li class="timeline-recent-row"
                    data-ui-card=(ui_card(&event.tool))
                    data-status=(event.status) {
                    time datetime=(crate::store::format_utc(event.at_ms / 1_000))
                        title=(crate::store::format_utc(event.at_ms / 1_000)) { (event.time) }
                    span class="timeline-recent-group" { (event.group) }
                    span class="timeline-recent-summary" { (event.summary) }
                }
            }
        }
    }
}

/// The right Live view. Terminal and Browser keep their live surfaces; Files is a read-only directory
/// listing whose first paint stays explicitly loading until the bounded panel endpoint confirms it.
/// The artifacts pane is the only payload surface (AI Ops UI §2.1). Cards link here; links name
/// the four artifact kinds without inlining a payload, and a machine with no recorded artifact
/// says so instead of painting a placeholder frame.
pub(crate) fn artifacts(view: &WorkspaceView) -> Markup {
    let browser = view
        .events
        .iter()
        .any(|event| event.tool.starts_with("browser."));
    let shot = view
        .events
        .iter()
        .any(|event| ui_card(&event.tool) == "screenshot");
    let diff = view.events.iter().any(|event| event.tool == "files.write");
    let log = view
        .events
        .iter()
        .any(|event| event.tool.starts_with("runs."));
    html! {
        section class="ops-artifacts" aria-label="Artifacts" {
            h2 { "Artifacts" }
            ul class="ops-artifact-links" {
                @if browser {
                    li { a href="/panel?view=live#browser-pane" { "Viewport · frame" } }
                }
                @if shot {
                    li { span { "Screenshot · recorded" } }
                }
                @if diff {
                    li { a href="/panel?view=live#file-diff-pane" { "Diff · recorded write" } }
                }
                @if log {
                    li { span { "Release/CI log · recorded" } }
                }
            }
            @if !browser && !shot && !diff && !log {
                p class="hint" { "No artifact has been recorded in this window." }
            }
        }
    }
}

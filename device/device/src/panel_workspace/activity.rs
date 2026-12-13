//! The AI activity pane: Session selection, the selected Session's state, the bounded
//! natural-language event list and each event's evidence.

use maud::{html, Markup};

use crate::panel;
use crate::panel::PanelFacts;

use super::{
    diff_path_from_args, empty_state, session_kind_attr, session_link_label, session_option_label,
    ui_card, WorkspaceView,
};

fn event_status_label(status: &str) -> &'static str {
    match status {
        "running" => "Working",
        "ok" => "Done",
        "failed" => "Failed",
        "refused" => "Refused",
        _ => "Unknown",
    }
}

/// The left AI activity pane: Session selection, current goal/state, bounded natural-language events
/// and their evidence. It renders the same projection the JSON endpoint serves.
pub(crate) fn activity(
    facts: &PanelFacts,
    view: &WorkspaceView,
    requested: Option<&str>,
) -> Markup {
    let selected = view
        .sessions
        .iter()
        .find(|session| view.selected_session.as_deref() == Some(session.id.as_str()));
    html! {
        section id="workspace-events" class="workspace-activity" aria-label="AI activity" {
            header class="workspace-pane-head" {
                h2 { "AI activity" }
            }
            div class="workspace-session-bar" {
                form class="workspace-session-form" method="get" action="/panel" {
                    // R10-365: the filter must stay on the Activity surface, not fall back to the
                    // Overview landing when the form's action drops the view parameter.
                    input type="hidden" name="view" value="activity" {}
                    label for="session-select" { "Activity filter" }
                    select id="session-select" name="session" {
                        option value="machine" selected[view.machine_work] { "Unattributed work" }
                        @if let Some(requested) = requested.filter(|_| view.missing_session) {
                            option value=(requested) selected { "Missing session " (requested) }
                        }
                        @for session in &view.sessions {
                            option value=(session.id) data-kind=[session_kind_attr(session)] selected[view.selected_session.as_deref() == Some(session.id.as_str())] {
                                (session_option_label(session))
                            }
                        }
                    }
                    button type="submit" { "View activity" }
                }
                nav class="workspace-session-links" aria-label="Workspace sessions" {
                    a class="workspace-session-link" href="?view=work&session=machine" data-session="machine"
                        data-active-session=[view.machine_work.then_some("true")]
                        aria-label="Current: unattributed work" { "Current" }
                    @for session in &view.sessions {
                        a class="workspace-session-link"
                            href=(format!("?view=work&session={}", session.id))
                            data-session=(session.id)
                            data-kind=[session_kind_attr(session)]
                            data-active-session=[(view.selected_session.as_deref() == Some(session.id.as_str())).then_some("true")]
                        {
                            (session_link_label(session))
                        }
                    }
                }
            }
            @if !view.audit_unreadable {
                p class="workspace-counts" {
                    span class="chip" { (view.counts.calls) " " (if view.counts.calls == 1 { "call" } else { "calls" }) }
                    span class=(if view.counts.failures > 0 { "chip warn" } else { "chip" }) { (view.counts.failures) " failures" }
                    span class=(if view.counts.refusals > 0 { "chip fail" } else { "chip" }) { (view.counts.refusals) " refused" }
                    @if view.truncated { span class="workspace-counts-caption" { "of newest 200" } }
                }
            }
            @if view.truncated {
                // The counts cover the whole filtered window while the list only paints the newest
                // page, so say both numbers up front: the operations are visible on the first screen
                // and the "100 calls" above them explains itself instead of reading like a blank card.
                p class="workspace-note" id="workspace-bounded"
                  // The audit-tail cut is a tooltip, so the visible sentence can state the counts
                  // without dropping the older-lines explanation for pointer users.
                  title=[facts.audit_truncated.then_some("The newest 200 lines; older lines are not shown.")] {
                    @if view.counts.calls > view.events.len() {
                        "Newest " (view.events.len()) " of " (view.counts.calls) " calls in this window."
                    } @else {
                        (view.counts.calls) " calls in this window."
                    }
                }
            }
            @if view.audit_unreadable {
                div id="workspace-unreadable" {
                    (empty_state("E3", "/panel?view=work"))
                }
            } @else if view.events.is_empty() && view.counts.calls == 0 && !view.missing_session {
                // A named Session with no rows is a filter result (E5), not a claim that the whole
                // machine has never recorded a call (E1). The machine window is E1.
                div id="workspace-empty" {
                    @if view.selected_session.is_some() {
                        (empty_state("E5", "/panel?view=work"))
                    } @else {
                        (empty_state("E1", "/activity"))
                    }
                }
            } @else {
                div class="workspace-event-scroll" {
                    ol class="workspace-event-list" id="workspace-event-list"
                        aria-label="AI activity events"
                        aria-describedby=[view.truncated.then_some("workspace-bounded")] {
                        @for event in &view.events {
                            // One renderer switch, one collapsed summary line, one status dot and
                            // one optional frame link: the typed-card contract of AI Ops UI §4.
                            li class="workspace-event ops-card"
                                data-event-id=(event.id)
                                data-event-key=(event.key)
                                data-group=(event.group)
                                data-ui-card=(ui_card(&event.tool))
                                data-status=(event.status)
                                data-session=[event.session.as_deref()]
                                data-txn=[event.txn.as_deref()]
                            {
                                time class="workspace-event-time"
                                    datetime=(crate::store::format_utc(event.at_ms / 1_000))
                                    title=(crate::store::format_utc(event.at_ms / 1_000))
                                { (event.time) }
                                div class="workspace-event-summary ops-card-summary" {
                                    span class="workspace-event-group" { (event.group) }
                                    p { (event.summary) }
                                    // A frame reference is a link into the artifacts pane, never an
                                    // inlined payload; cards without a frame simply show no anchor.
                                    @if event.tool.starts_with("browser.") || ui_card(&event.tool) == "screenshot" {
                                        a class="ops-card-frame" href=(format!("/panel?view=live&session={}", event.session.as_deref().unwrap_or("machine"))) {
                                            "Frame"
                                        }
                                    }
                                    // A bounded diff is offered only for a write row that recorded
                                    // a path. The id is shared across rows; JS selects by data-path.
                                    @if event.tool == "files.write" {
                                        @if let Some(path) = diff_path_from_args(&event.args) {
                                            button class="files-diff-button" type="button"
                                                data-path=(path)
                                                data-session=(event.session.as_deref().unwrap_or("machine")) {
                                                "Show what changed"
                                            }
                                        }
                                    }
                                }
                                span class=(if event.status == "ok" { "chip ok" } else if event.status == "failed" { "chip fail" } else { "chip warn" }) {
                                    (event_status_label(&event.status))
                                }
                                details class="workspace-event-evidence" {
                                    summary { "Evidence" }
                                    dl {
                                        dt { "Tool" }
                                        dd class="mono" data-evidence="tool" { (event.tool) }
                                        dt { "Arguments" }
                                        dd class="mono" data-evidence="arguments" { (if event.args.is_empty() { "(none recorded)" } else { event.args.as_str() }) }
                                        dt { "Outcome" }
                                        dd data-evidence="outcome" { (if event.outcome.is_empty() { "not recorded" } else { event.outcome.as_str() }) }
                                        dt hidden[event.txn.is_none()] { "Transaction" }
                                        dd class="mono" data-evidence="transaction" hidden[event.txn.is_none()] {
                                            (event.txn.as_deref().unwrap_or("not recorded"))
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            // The explanatory state and the End button follow the operations: the first screen of the
            // card leads with the session selector, the counts and the event list, not with a heading
            // and a disabled button over a clipped window that reads as empty.
            @if view.missing_session {
                p class="workspace-note" role="alert" {
                    "Session " (requested.unwrap_or("(unknown)")) " is not in this workspace window. No other Session was substituted."
                }
            } @else if view.machine_work {
                p class="workspace-session-summary" {
                    h3 { "Showing: unattributed work" }
                    p class="hint" { "Operations with no Session attribution stay here; the panel does not guess an owner." }
                }
            } @else if let Some(session) = selected {
                div class="workspace-session-summary" {
                    h3 { (session.id) }
                    p class="hint" {
                        (session.state) " · " (session.holder)
                        " · started " (if session.started_at_ms == 0 { "just now".to_owned() } else { panel::local_at(session.started_at_ms).map(|at| at.format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_else(|| "time unavailable".to_owned()) })
                    }
                    @if !session.shell.is_empty() {
                        p class="hint mono" { (session.shell) }
                    }
                    @if let Some(goal) = &session.goal {
                        p class="workspace-goal" {
                            span class="claim-badge" { "CLAIM" } " " (goal)
                            @if let Some(by) = &session.goal_by { " · set by " (by) }
                        }
                    } @else {
                        p class="workspace-goal none" { "No goal set." }
                    }
                    @if let Some(id) = &session.open_txn {
                        p class="hint" {
                            "Open transaction " span class="mono" { (id) }
                            @if let Some(purpose) = &session.open_purpose { " — " (purpose) }
                        }
                    }
                    @if let (Some(tool), Some(at)) = (&session.last_call, session.last_call_at_ms) {
                        p class="hint" { "Last call " span class="mono" { (tool) } " · " (panel::local_at(at).map(|at| at.format("%H:%M:%S").to_string()).unwrap_or_default()) }
                    }
                }
            } @else {
                p class="workspace-session-summary none" { "No Session on this machine." }
            }
            button id="session-end" class="workspace-session-end" type="button"
                data-session=[selected.map(|session| session.id.as_str())]
                disabled[selected.as_ref().map_or(true, |session| session.open_txn.is_none())] {
                "End work session"
            }
        }
    }
}

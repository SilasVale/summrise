//! The workspace hero and Session labels: the machine summary, the Session selector's
//! wording, and the Terminal id the browser may attach to.

use maud::{html, Markup};

use crate::panel::PanelFacts;

use super::{WorkspaceSession, WorkspaceView};

/// The explicitly selected Session id, even when its Terminal is closed, stale or not yet known.
/// An explicit id must reach the browser so it can report that fact instead of attaching another
/// Session. With no explicit id, the projection's default selection still reaches the Terminal pane.
pub(crate) fn terminal_session(view: &WorkspaceView, requested: Option<&str>) -> Option<String> {
    // A work id names a recorded stream, not a terminal, so it never reaches a terminal pane. An
    // explicit non-work id still reaches it even when unknown, so the browser can report "missing
    // session" instead of attaching a different one. The projection's implicit fallback is kept
    // only when it is a well-formed `session-<n>` that `SessionId::parse` accepts.
    let is_work = |id: &str| id.starts_with("work-");
    requested
        .filter(|id| *id != "machine" && !is_work(id))
        .map(str::to_owned)
        .or_else(|| {
            view.selected_session
                .as_deref()
                .filter(|id| !is_work(id))
                .and_then(|id| {
                    crate::capabilities::terminal::SessionId::parse(id)
                        .map(|parsed| parsed.as_str().to_owned())
                })
        })
}

/// The lightweight machine hero: identity and the two doors, not another row of settings cards.
#[allow(dead_code)] // Kept as the tested hero renderer; the final shell places identity in the sidebar.
pub(crate) fn hero(facts: &PanelFacts) -> Markup {
    let linked = facts.console_url.as_deref().filter(|url| !url.is_empty());
    html! {
        section class="hero page-head workspace-hero" {
            div class="hero-identity" {
                p class="eyebrow" { "Device runtime" }
                h1 { "This machine" }
                p class="meta" {
                    span class="chip ok" { "Running" } " · Version " (facts.version) " · " (facts.channel) " · loopback only"
                }
                @if let Some(url) = linked {
                    p class="lede" { "Linked to " span class="mono" { (url) } ". The console can reach this machine from anywhere." }
                } @else {
                    p class="lede" { "Not linked to a console. Enroll once to reach this machine from anywhere." }
                }
            }
            div class="actions" {
                @if let Some(url) = linked {
                    a class="button primary" href=(url) target="_blank" rel="noopener noreferrer" { "Open console" }
                } @else {
                    a class="button primary btn-primary" href="#enroll-form" { "Link this machine to a console" }
                }
                a class="button btn-secondary" href="#machine-details" { "Machine details" }
            }
        }
    }
}

/// A work session is not a terminal: the selector says so in words and marks the option/link so a
/// client can tell the two namespaces apart without parsing the id.
pub(crate) fn session_kind_attr(session: &WorkspaceSession) -> Option<&'static str> {
    (session.kind == "work").then_some("work")
}

pub(crate) fn session_option_label(session: &WorkspaceSession) -> String {
    if session.kind == "work" {
        format!("Work session {}", session.id)
    } else if session.kind.is_empty() {
        format!("Recorded session {}", session.id)
    } else {
        format!("{} {}", session.kind, session.id)
    }
}

pub(crate) fn session_link_label(session: &WorkspaceSession) -> String {
    if session.kind == "work" {
        format!("Work session {}", session.id)
    } else if session.kind.is_empty() {
        format!("Recorded {}", session.id)
    } else {
        format!("{} {}", session.kind, session.id)
    }
}

//! The panel's view rendering: navigation, the four views and the page shell they share.
//!
//! Everything here is a pure function of the facts the HTTP handler read once
//! ([`super::PanelFacts`]). This module renders; it reads no device state of its own.

use chrono::{Local, TimeZone};
use maud::{html, Markup, PreEscaped, DOCTYPE};

use crate::panel_workspace;

use super::{style_sheet, EnrollOutcome, PanelFacts, BRAND_MARK, COPY_SCRIPT};

/// The four first-class views. Activity is a preset of the workspace feed (all card kinds, no
/// Session filter) reached by `/activity` or `?view=activity`; it is not a separate legacy page.
/// Anything else (legacy anchors, a bare `?session=`, an unknown name) resolves to Overview.
pub(super) fn final_view(requested: Option<&str>) -> &'static str {
    match requested.unwrap_or("overview") {
        "activity" | "activity-all" => "activity",
        "work" | "history" => "work",
        "live" | "terminal" => "live",
        "machine" | "machine-details" | "settings" => "machine",
        _ => "overview",
    }
}

fn view_href(view: &str, session: Option<&str>) -> String {
    match session {
        Some(id) if !id.is_empty() => format!("/panel?view={view}&session={id}"),
        _ => format!("/panel?view={view}"),
    }
}

/// ONE navigation surface: the desktop rail, the phone disclosure and the phone app bar all list
/// the same four destinations — Overview, Activity, Terminal, Machine. The old "Workspace views"
/// nav and the machine identity card (which repeated the Running status) are gone. Each rendered
/// route nav (`nav.local-nav`) owns exactly one `aria-current="page"`; the phone tab bar marks its
/// selection with `data-active-view` instead, which is the non-route selection token.
fn panel_navigation(facts: &PanelFacts, view: &str, session: Option<&str>) -> Markup {
    let _ = facts;
    // Timeline is a detail of Overview, so its rail selection is Overview. Activity is a preset of
    // the same feed and owns its own destination. Both have exactly one current route link.
    let current = match view {
        "work" => "overview",
        "activity" => "activity",
        "live" => "live",
        "machine" => "machine",
        _ => "overview",
    };
    let destinations = [
        ("Overview", "/panel".to_owned(), "overview", "O"),
        ("Activity", "/activity".to_owned(), "activity", "A"),
        ("Terminal", view_href("live", session), "live", "T"),
        (
            "Machine",
            "/panel?view=machine#machine-details".to_owned(),
            "machine",
            "M",
        ),
    ];
    let route_links = html! {
        @for (label, href, name, icon) in &destinations {
            a href=(href) data-machine-view=(name)
                aria-current=[(*name == current).then_some("page")] {
                span class="local-nav-icon" aria-hidden="true" { (icon) }
                span class="local-nav-text" { (label) }
            }
        }
    };
    let menu_links = html! {
        @for (label, href, name, icon) in &destinations {
            a href=(href) data-machine-view=(name)
                aria-current=[(*name == current).then_some("page")] {
                span class="local-nav-icon" aria-hidden="true" { (icon) }
                span class="local-nav-text" { (label) }
            }
        }
    };
    let tab_links = html! {
        @for (label, href, name, icon) in &destinations {
            a href=(href) data-machine-view=(name)
                data-active-view=[(*name == current).then_some("true")] {
                span class="tab-icon" aria-hidden="true" { (icon) }
                (label)
            }
        }
    };
    html! {
        a class="device-skip" href="#content" { "Skip to content" }
        aside class="local-sidebar" aria-label="This machine" {
            nav class="local-nav" aria-label="Machine navigation" { (&route_links) }
        }
        details class="local-mobile-menu" {
            summary { "Summrise · Menu" }
            nav class="local-nav" aria-label="Machine navigation" { (&menu_links) }
        }
        nav class="local-tabbar" aria-label="Machine app bar" { (&tab_links) }
    }
}

/// One h1 per page and one global affordance: the Machine details section opens from here, so no
/// second status line is needed in a footer and no machine identity card is needed in the rail.
fn final_head(view: &str, session: Option<&str>) -> Markup {
    let (title, action) = match view {
        "work" => (
            "Timeline",
            html! {
                span class="final-pill" role="status" {
                    span class="dot" aria-hidden="true" {}
                    "Following live · on"
                }
            },
        ),
        "activity" => ("Activity", html! {}),
        "live" => ("Terminal", html! {}),
        "machine" => ("Machine", html! {}),
        _ => ("Overview", html! {}),
    };
    let _ = session;
    html! {
        header class="topbar local-topbar final-head" {
            span class="local-brand-mark" aria-hidden="true" { (PreEscaped(BRAND_MARK)) }
            h1 { (title) }
            div class="head-meta" {
                (action)
                a class="final-link head-machine" href="/panel?view=machine#machine-details" { "Machine details" }
            }
        }
    }
}

/// Overview is the default landing. Its hierarchy is fixed: four compact tiles (machine/runtime,
/// version, console, calls), then at most two real actions, then what is running, then the recent
/// timeline with its Activity-preset entry. Version is printed exactly once, in the second tile;
/// the Machine details section owns the raw build facts and does not repeat that version.
fn overview_view(
    facts: &PanelFacts,
    projected: &panel_workspace::WorkspaceView,
    session: Option<&str>,
) -> Markup {
    let console_url = facts.console_url.as_deref().filter(|url| !url.is_empty());
    // One denominator for both surfaces: the projected call count, not the raw audit-line count
    // (which also holds boot/refusal rows and used to contradict the workspace chip).
    let calls = projected.counts.calls;
    let scope = session.filter(|id| !id.is_empty()).unwrap_or("machine");
    let version = if facts.version.is_empty() {
        "not recorded"
    } else {
        facts.version.as_str()
    };
    html! {
        header class="ops-status" aria-label="Machine status" {
            div class="ops-status-identity" {
                span class="ops-status-brand" { "Summrise" }
                span class="ops-status-machine" { (scope) }
            }
            // No inert mode buttons: without a real stream-mode controller they were dead controls
            // whose aria-pressed never changed. One honest status label owns the fact instead.
            div class="ops-status-right" {
                span class="final-pill" role="status" {
                    span class="dot" aria-hidden="true" {}
                    "Live"
                }
            }
        }
        p class="ops-live-region" role="status" aria-live="polite" aria-atomic="true" {}
        div class="final-strip" role="group" aria-label="Machine at a glance" {
            div class="final-stat" { p class="label" { "Machine · Runtime" } p class="value" { "Running" } }
            div class="final-stat" id="overview-version" { p class="label" { "Version" } p class="value" { "v" (version) } }
            div class="final-stat" { p class="label" { "Console" } p class="value" {
                @if let Some(url) = console_url {
                    a class="final-link" href=(url) target="_blank" rel="noopener noreferrer" { "Open console" }
                } @else {
                    a class="final-link" href="/panel?view=machine#enroll-form" { "Link a console" }
                }
            } }
            div class="final-stat" { p class="label" { "Calls" } p class="value" { (calls) " recorded" } }
        }
        section class="final-card" aria-labelledby="overview-attention" {
            h2 id="overview-attention" { "Needs your attention" }
            div class="final-attention" {
                @if let Some(url) = console_url {
                    div class="final-attention-row" {
                        span { "Console link is active." }
                        a class="final-btn" href=(url) target="_blank" rel="noopener noreferrer" { "Open console" }
                    }
                } @else {
                    div class="final-attention-row" {
                        span { "This machine is not linked to a console." }
                        a class="final-btn" href="/panel?view=machine#enroll-form" { "Enroll this machine" }
                    }
                }
                div class="final-attention-row" {
                    span { "Update status has not been checked yet." }
                    a class="final-btn secondary" href="/panel?view=machine#updates" { "Check now" }
                }
            }
        }
        section class="final-card" aria-labelledby="overview-running" {
            h2 id="overview-running" { "What's running now" }
            @if projected.events.is_empty() {
                div class="final-empty" {
                    p { "No call has been recorded on this machine yet." }
                    a class="final-btn" href=(view_href("live", session)) { "Open Terminal" }
                }
            } @else {
                ul class="final-running-list" {
                    @for event in projected.events.iter().take(3) {
                        li {
                            time datetime=(crate::store::format_utc(event.at_ms / 1_000)) { (event.time) }
                            span { (event.summary) }
                        }
                    }
                }
                a class="final-link" href="/activity" { "See all activity" }
            }
        }
        section class="final-card" aria-labelledby="overview-timeline" {
            h2 id="overview-timeline" { "Recent timeline" }
            a class="final-chip" href="/activity" data-activity-preset="all" { "Activity · all cards" }
            (panel_workspace::recent_timeline(projected, 5))
        }
    }
}

/// Activity is a preset of the workspace feed, not a second legacy page: all card kinds, no Session
/// filter. `/activity` renders this view; `?view=activity&ui_card=all` is the same canonical preset.
fn activity_view(projected: &panel_workspace::WorkspaceView) -> Markup {
    // A second copy of `panel_workspace::activity` would duplicate ids (session-select,
    // workspace-events, ...) while both view panes are in the DOM. The preset reuses the SAME
    // projection and renderer as the Overview timeline, with all card kinds and no Session filter.
    html! {
        section class="final-card activity-preset" aria-labelledby="activity-preset-heading" {
            h2 id="activity-preset-heading" { "Activity · all cards" }
            p class="hint" { "The newest recorded operations, with no card type or Session filtered out." }
            a class="final-chip" href="/panel" data-activity-preset="overview" { "Back to Overview" }
        }
        section class="final-card" aria-label="Recorded activity" {
            (panel_workspace::recent_timeline(projected, panel_workspace::WORKSPACE_EVENTS))
        }
    }
}

/// Work: a master-detail surface. The activity list is the master; the detail is one object.
fn work_view(
    facts: &PanelFacts,
    projected: &panel_workspace::WorkspaceView,
    requested: Option<&str>,
) -> Markup {
    // The detail is the same projection as the master list. A selected Session must be named and
    // counted here too; the old static "No Session selected / Evidence · 0 items" contradicted it.
    let (heading, empty_copy) = match projected.selected_session.as_deref() {
        Some(id) => (
            format!("Session {id}"),
            format!("Calls and evidence recorded for {id}."),
        ),
        None if projected.machine_work => (
            "Unattributed work".to_owned(),
            "Calls with no Session are listed here.".to_owned(),
        ),
        None => (
            "No Session selected".to_owned(),
            "Choose a Session on the left to see its calls and evidence.".to_owned(),
        ),
    };
    let evidence = projected.counts.calls;
    html! {
        div class="final-master-detail" {
            (panel_workspace::activity(facts, projected, requested))
            (panel_workspace::artifacts(projected))
            section class="final-detail" aria-label="Selected work" {
                button class="sheet-back" type="button" aria-label="Back to sessions" { "‹ Sessions" }
                p class="crumb" { "Work / Sessions" }
                h2 { (heading) }
                div class="final-empty" {
                    p { (empty_copy) }
                }
                h3 { "Evidence · " (evidence) " items" }
                p class="hint" { "The full ledger stays at " a href="/activity" { "/activity" } "." }
            }
        }
    }
}

/// Live: one full-width tool at a time, with a compact pty/serial rail. Terminal is the default.
fn live_view_final(
    terminal: Markup,
    selected: Option<&str>,
    initial: &str,
    diff_trigger: Option<(&str, &str)>,
) -> Markup {
    html! {
        div class="final-live" data-session=[selected] {
            (panel_workspace::live_view(selected, initial, terminal, diff_trigger))
        }
    }
}

/// Machine: one grouped settings container. Raw facts stay inside this disclosure, never on the
/// other three views.
fn machine_view_final(facts: &PanelFacts, outcome: Option<&EnrollOutcome>) -> Markup {
    html! {
        div class="final-settings" {
            p class="local-nav-label" { "This machine · settings" }
            (machine_details(facts, outcome))
        }
    }
}

#[allow(dead_code)] // Kept as the stable render entry used by the render tests.
fn render(
    facts: &PanelFacts,
    outcome: Option<&EnrollOutcome>,
    requested: Option<&str>,
    source_boot: &str,
) -> Markup {
    render_with_view(facts, outcome, requested, None, source_boot)
}

pub(super) fn render_with_view(
    facts: &PanelFacts,
    outcome: Option<&EnrollOutcome>,
    requested: Option<&str>,
    view_param: Option<&str>,
    source_boot: &str,
) -> Markup {
    let view = final_view(view_param);
    let projected = panel_workspace::project(
        facts,
        requested,
        panel_workspace::WORKSPACE_EVENTS,
        source_boot,
    );
    let selected_terminal = panel_workspace::terminal_session(&projected, requested);
    // Terminal is the default tool; a recorded browser event still honours SSR first paint.
    let initial_view = if projected
        .events
        .first()
        .map(|event| event.tool.starts_with("browser."))
        .unwrap_or(false)
    {
        "browser"
    } else {
        "terminal"
    };
    let terminal = terminal_panel(facts);
    // The Files diff trigger needs the newest recorded write path, which Work owns in the flat IA.
    let diff_trigger = projected.events.iter().find_map(|event| {
        (event.tool == "files.write")
            .then(|| panel_workspace::diff_path_from_args(&event.args))
            .flatten()
            .map(|path| {
                (
                    path,
                    event.session.as_deref().unwrap_or("machine").to_owned(),
                )
            })
    });
    let diff_trigger = diff_trigger
        .as_ref()
        .map(|(path, session)| (path.as_str(), session.as_str()));

    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="summrise-panel" content=(facts.panel_token);
                title { "Summrise — this machine" }
                link rel="stylesheet" href="/panel/xterm.css";
                style { (PreEscaped(style_sheet())) }
            }
            body class="app local-workspace" data-machine-view=(view) {
                (panel_navigation(facts, view, requested))
                div class="local-workspace-body" {
                    (final_head(view, requested))
                    main id="content" tabindex="-1" {
                        div class="final-view" data-view-pane="overview" hidden[view != "overview"] {
                            (overview_view(facts, &projected, requested))
                        }
                        div class="final-view" data-view-pane="activity" hidden[view != "activity"] {
                            (activity_view(&projected))
                        }
                        div class="final-view" data-view-pane="work" hidden[view != "work"] {
                            (work_view(facts, &projected, requested))
                        }
                        div class="final-view" data-view-pane="live" hidden[view != "live"] {
                            (live_view_final(terminal, selected_terminal.as_deref(), initial_view, diff_trigger))
                        }
                        div class="final-view" data-view-pane="machine" hidden[view != "machine"] {
                            (machine_view_final(facts, outcome))
                        }
                    }
                    // One status strip in Overview owns the status; a second footer status line and
                    // its duplicate Machine link are gone — the top bar opens Machine details.
                    pre id="diagnostics" hidden { (diagnostics(facts)) }
                }
                // R10-365 / perf: xterm and the terminal client are only fetched and parsed on the
                // Terminal view. Overview and Activity never pay the 506 ms xterm parse at DCL.
                @if view == "live" {
                    script src="/panel/xterm.js" {}
                    script src="/panel/addon-fit.js" {}
                    script src="/panel/panel-terminal.js" {}
                }
                script src="/panel/panel-workspace.js" {}
                script { (PreEscaped(COPY_SCRIPT)) }
            }
        }
    }
}

/// Terminal keeps its existing registry and element ids. Serial inputs are a closed disclosure, so
/// the common path is a single New pty action and Close rather than five equal-weight controls.
fn terminal_panel(facts: &PanelFacts) -> Markup {
    html! {
        div id="terminal" class="term-panel-body" {
            div class="term-panel-heading" {
                h3 { "Terminal" }
                p class="hint" { "Open a pty or a serial line on this machine. Loopback only; a session does not survive a device restart." }
            }
            div class="term-controls final-term-tools" {
                div class="term-new" role="group" aria-label="New terminal session" {
                    button id="term-pty" class="btn-secondary" type="button" { "New terminal" }
                    label class="term-attach-label" for="term-attach-select" { "Choose a live session" }
                    select id="term-attach-select" disabled[facts.sessions.is_empty()] aria-describedby="term-attach-reason" {
                        @if facts.sessions.is_empty() {
                            option value="" { "No live session" }
                        } @else {
                            @for session in &facts.sessions {
                                option value=(session.id) { (session.kind) " " (session.id) " · " (session.holder) }
                            }
                        }
                    }
                    button id="term-attach" class="btn-secondary" type="button" disabled[facts.sessions.is_empty()] aria-describedby="term-attach-reason" { "Attach session" }
                    span id="term-attach-reason" class="p2-reason" {
                        @if facts.sessions.is_empty() {
                            "No live session to attach. Open a terminal first."
                        } @else {
                            "A live session is available to attach."
                        }
                    }
                    details id="term-serial-details" class="term-serial-details" {
                        summary { "Open serial…" }
                        div class="term-serial-fields" role="group" aria-label="New serial session" {
                            div class="term-field" {
                                label for="term-port" { "Serial port" }
                                input id="term-port" type="text" placeholder="COM3" value="COM3" aria-label="Serial port" title="Serial port";
                            }
                            div class="term-field" {
                                label for="term-baud" { "Baud rate" }
                                input id="term-baud" type="number" placeholder="115200" value="115200" aria-label="Baud rate" title="Baud rate";
                            }
                            button id="term-serial" class="btn-secondary" type="button" { "Open serial" }
                        }
                    }
                }
                button id="term-close" class="term-close btn-tone-danger" type="button" disabled[facts.sessions.is_empty()] aria-describedby="term-close-reason" { "Close" }
                span id="term-close-reason" class="p2-reason" {
                    @if facts.sessions.is_empty() {
                        "No live session to close."
                    } @else {
                        "Closes the attached terminal session."
                    }
                }
            }
            div class="term-surface" {
                div id="term-host" class="term-host" {}
                div class="term-empty" {
                    p class="term-empty-label" { "No pty or serial session is attached." }
                    p class="term-empty-hint" { "Open a terminal or a serial line to start." }
                    button id="term-empty-pty" class="term-empty-cta btn-secondary" type="button" { "New terminal" }
                }
            }
            p class="hint" id="term-status" role="status" { "Uses the selected Session." }
            button id="term-reconnect" class="btn-secondary" type="button" hidden { "Reconnect" }
            button id="term-retry" type="button" hidden { "Retry terminal list" }
            div id="terminal-sessions" class="term-sessions final-session-rail" {
                @if facts.sessions.is_empty() {
                    span class="rail-item" { "No live session on this machine." }
                } @else {
                    ul class="term-session-list" {
                        @for session in &facts.sessions {
                            li {
                                a class="workspace-session-link term-session-link rail-item"
                                    href=(format!("/panel?view=live&session={}", session.id))
                                    data-session=(session.id)
                                {
                                    span class="dot" aria-hidden="true" {}
                                    span class="sr-only" { (if session.alive { "live" } else { "ended" }) ", " }
                                    (session.kind) " " (session.id) " · " (session.holder)
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Connection, enrollment, MCP configuration, Build, Updates and Diagnostics remain available, but
/// behind one collapsed disclosure so they cannot compete with the AI workspace above.
fn machine_details(facts: &PanelFacts, outcome: Option<&EnrollOutcome>) -> Markup {
    let attempt = facts
        .console_attempt
        .as_ref()
        .filter(|note| note.attempts > 0);
    let linked = facts.console_url.as_deref().filter(|url| !url.is_empty());
    let digest = if facts.sha256.is_empty() {
        "unverified"
    } else {
        facts.sha256.as_str()
    };
    let digest_short: String = digest.chars().take(16).collect();
    let chip = match (linked, attempt) {
        (Some(_), _) => html! {
            span id="console-chip" class="chip ok" { "linked" }
        },
        (None, Some(note)) => html! {
            span id="console-chip" class="chip warn" { "retried after " (note.attempts) }
        },
        (None, None) => html! {
            span id="console-chip" class="chip muted" { "not linked" }
        },
    };
    let state_rows = state_rows(facts.state.as_ref());
    let update = facts.state.as_ref().and_then(|state| state.get("update"));
    let update_phase = update
        .and_then(|update| update.get("phase"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("not recorded");
    let update_target = update
        .and_then(|update| update.get("to"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("none");
    let update_outcome = update
        .and_then(|update| update.get("outcome"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("none");
    let update_last = update
        .and_then(|update| update.get("lastResultAtMs"))
        .and_then(serde_json::Value::as_u64)
        .and_then(local_moment);
    let update_last_check = update
        .and_then(|update| update.get("lastCheck"))
        .and_then(|check| check.get("atMs"))
        .and_then(serde_json::Value::as_u64)
        .and_then(local_moment);
    let event_rows = event_rows(&facts.events);
    let config = local_config(facts);

    html! {
        details id="machine-details" class="machine-details" open[outcome.is_some()] {
            summary {
                span { "Machine details" }
                span class="hint" { "Enrollment · Connection · Build · Updates · Diagnostics" }
            }
            div class="machine-details-body" {
                div class="machine-copy-tools" {
                    button id="copy" type="button" data-copy="diagnostics" data-status="machine-copy-status" data-label="Copy diagnostics"
                        data-copied="Diagnostics copied." data-refused="The clipboard refused; select the diagnostics below and copy them." {
                        "Copy diagnostics"
                    }
                    span class="copy-status" id="machine-copy-status" role="status" {}
                }
                div class="machine-detail-grid" {
                    section id="console-settings" class="machine-detail-section" {
                        h3 { "Console" } (chip)
                        @if let Some(url) = linked {
                            dl id="console" {
                                dt { "Console" }
                                dd class="mono" { (url) }
                            }
                            @if let Some(note) = attempt {
                                p class="hint" {
                                    "Last attempt: retried after " (note.attempts) " " (failure_noun(note.attempts)) " — " (note.reason)
                                }
                            }
                            details class="secondary" open[outcome.is_some()] {
                                summary { "Replace the console link" }
                                (enroll_form(facts, outcome))
                            }
                        } @else {
                            p class="hint" {
                                "In the console, create a one-time enrollment code; paste the URL and the code here."
                            }
                            @if let Some(note) = attempt {
                                dl id="console" {
                                    dt { "Link" }
                                    dd { "retried after " (note.attempts) " " (failure_noun(note.attempts)) }
                                    dt { "Reason" }
                                    dd {
                                        @if note.reason.is_empty() { "(none given)" } @else { (note.reason) }
                                    }
                                }
                            }
                            (enroll_form(facts, outcome))
                        }
                    }
                    section id="mcp" class="machine-detail-section" {
                        h3 { "Connect a client" }
                        p class="hint" {
                            "For an MCP client on this machine. The path below is where it reads the token; the device protects the file so only this account can open it. The token is never printed here."
                        }
                        dl id="local" {
                            dt { "MCP endpoint" }
                            dd id="local-endpoint" class="mono" { (facts.mcp_endpoint) }
                            dt { "Install token" }
                            dd id="local-token-file" class="mono" { (facts.token_file) }
                            dt { "Read it" }
                            dd id="local-token-command" class="mono" { (facts.token_command) }
                        }
                        details class="secondary" {
                            summary { "Client configuration" }
                            pre class="config" id="local-config" { (config) }
                            button
                                id="copy-local"
                                type="button"
                                data-copy="local-config"
                                data-status="local-copy-status"
                                data-label="Copy local MCP config"
                                data-copied="Config copied. Paste it into your MCP client and add the token."
                                data-refused="The clipboard refused; select the config and copy it."
                            {
                                "Copy local MCP config"
                            }
                            p class="hint" id="local-copy-status" role="status" {}
                        }
                    }
                    section id="maintenance" class="machine-detail-section" {
                        h3 { "Build" }
                        dl id="build" {
                            // R10-365: the version token lives once, in the Overview tile. An
                            // unsigned checkout never borrows a release channel it did not earn.
                            dt { "Channel" }
                            dd {
                                @if facts.sha256.is_empty() {
                                    "dev build · unsigned checkout"
                                } @else {
                                    (facts.channel)
                                }
                            }
                            dt { "Binary sha256" }
                            dd class="mono" title=(digest) { (digest_short) }
                        }
                        h3 { "Updates" }
                        dl id="updates" {
                            dt { "Phase" }
                            dd { (update_phase) }
                            dt { "Last target" }
                            dd { (update_target) }
                            dt { "Last outcome" }
                            dd { (update_outcome) }
                            dt { "Last result" }
                            dd {
                                @if let Some((local, exact)) = &update_last {
                                    time datetime=(exact) title=(exact) { (local) }
                                } @else {
                                    "never"
                                }
                            }
                            dt { "Last check" }
                            dd {
                                @if let Some((local, exact)) = &update_last_check {
                                    time datetime=(exact) title=(exact) { (local) }
                                } @else {
                                    "not recorded"
                                }
                            }
                        }
                        form method="post" action="/api/panel/update" {
                            input type="hidden" name="panel_token" value=(facts.panel_token);
                            button id="update-now" type="submit" { "Check for updates now" }
                        }
                        p id="update-status" class="hint" role="status" hidden {}
                        p class="hint" {
                            "The device checks its configured update source on its own. A release is applied only after the signature, digest, channel and revocation checks pass."
                        }
                    }
                    section id="machine-diagnostics" class="machine-detail-section" {
                        h3 { "Diagnostics" }
                        dl id="state" {
                            @for (key, value, mono) in &state_rows {
                                dt { (key) }
                                @if *mono {
                                    dd class="mono" { (value) }
                                } @else {
                                    dd { (value) }
                                }
                            }
                        }
                        h3 { "Recent events" }
                        table {
                            thead {
                                tr {
                                    th scope="col" { "when" }
                                    th scope="col" { "event" }
                                }
                            }
                            tbody id="events" {
                                @for row in &event_rows {
                                    tr {
                                        td { (row.when) }
                                        td {
                                            (row.what)
                                            @if let Some(kind) = &row.kind {
                                                span class="kind" { (kind) }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        p class="none" id="no-events" hidden[!facts.events.is_empty()] {
                            "No event has been recorded on this machine."
                        }
                    }
                }
            }
        }
    }
}

/// The enrollment form, shown directly when unlinked and inside the replace disclosure when linked.
fn enroll_form(facts: &PanelFacts, outcome: Option<&EnrollOutcome>) -> Markup {
    html! {
    form id="enroll-form" method="post" action="/panel/enroll" autocomplete="off" {
        input type="hidden" name="panel_token" value=(facts.panel_token);
        h3 { "Enrol this machine" }
        p class="hint" {
            "Paste the console URL and the one-time code from the console's “New enrollment code”."
        }
        label for="enroll-console" { "Console URL" }
        input
            id="enroll-console"
            name="console_url"
            type="text"
            spellcheck="false"
            placeholder="https://console.example"
            required;
        label for="enroll-code" { "One-time code" }
        input
            id="enroll-code"
            name="code"
            type="text"
            spellcheck="false"
            autocomplete="off"
            required;
        label class="check" {
            input id="enroll-force" name="force" type="checkbox" value="on";
            " Replace an existing enrollment"
        }
        p class="hint" {
            "Replacing rotates this machine's console token; the token the console issued before stops working."
        }
        label class="check" {
            input id="enroll-plaintext" name="allow_plaintext" type="checkbox" value="on";
            " Allow plaintext HTTP to a console on a trusted tunnel"
        }
        p class="hint" {
            "Only for a console reached over a private tunnel (WireGuard, Tailscale, an SSH forward): the code and the returned token cross this connection."
        }
        button id="enroll-submit" type="submit" { "Enroll" }
        @if let Some(outcome) = outcome {
            (banner(outcome))
        } @else {
            p id="enroll-status" role="status" {}
        }
    }
        }
}

pub(super) fn banner(outcome: &EnrollOutcome) -> Markup {
    match outcome {
        EnrollOutcome::Enrolled => html! {
            p class="enroll-status ok" id="enroll-status" role="status" {
                "Enrolled. If the device is restarting to connect, reload this panel in a few seconds; otherwise restart the SummriseLaunch service and reload."
            }
        },
        EnrollOutcome::Failed(code) => html! {
            p class="enroll-status error" id="enroll-status" role="status" {
                "Enrolment failed (" (code) "): " (failure_sentence(code))
            }
        },
    }
}

/// The stable redirect code, in the operator's words. The code is what travels in the URL; this is
/// what the form's reader sees, and the enrollment module's longer sentence stays on `/api/enroll`.
fn failure_sentence(code: &str) -> &'static str {
    match code {
        "bootstrap" => "console-bootstrap.json is not readable as a bootstrap",
        "usage" => "the form is missing the console URL or the one-time code",
        "bad_url" => {
            "the console URL must be an absolute https URL (plain http only for a loopback host)"
        }
        "data_dir" => "the device could not create its data directory",
        "identity" => "the device could not read or mint its identity",
        "console_unreachable" => "the device could not reach the console",
        "console_status" => "the console answered an unexpected status",
        "console_refused" => "the console refused the one-time code or the signature",
        "bad_response" => "the console answered a body the device could not read",
        "console_file" => "the existing console link could not be read",
        "token_conflict" => {
            "a console token already exists; tick “Replace an existing enrollment” to rotate it"
        }
        "write" => "the device could not write the console link",
        "protect" => "the device could not protect the token file",
        "unauthorized" => "this page did not carry this boot's panel token",
        _ => "the device refused the enrollment",
    }
}

fn failure_noun(attempts: u8) -> &'static str {
    if attempts == 1 {
        "failed attempt"
    } else {
        "failed attempts"
    }
}

fn local_config(facts: &PanelFacts) -> String {
    [
        "# Local MCP (this machine)".to_owned(),
        "- id: mcp-summrise-local".to_owned(),
        "  name: '@deepseek-ai/dsh-mcp-client'".to_owned(),
        "  config:".to_owned(),
        "    serverName: summrise-local".to_owned(),
        "    transport: streamable-http".to_owned(),
        format!("    url: {}", facts.mcp_endpoint),
        "    headers:".to_owned(),
        format!(
            "      Authorization: Bearer <contents of {}>",
            facts.token_file
        ),
    ]
    .join("\n")
}

/// `(label, value, is-structured)`: the state document as the table the page prints. A structured
/// value is shown as compact JSON, which is what the HTML page's `JSON.stringify` produced.
fn state_rows(state: Option<&serde_json::Value>) -> Vec<(String, String, bool)> {
    match state {
        None => vec![("state.json".to_owned(), "unreadable".to_owned(), false)],
        Some(serde_json::Value::Object(entries)) => entries
            .iter()
            // Raw audit keys belong to "Copy diagnostics", not to product-visible copy.
            .filter(|(key, _)| !matches!(key.as_str(), "lastVerdict" | "repairOffset"))
            .map(|(key, value)| {
                let structured = matches!(
                    value,
                    serde_json::Value::Array(_)
                        | serde_json::Value::Object(_)
                        | serde_json::Value::Null
                );
                let text = match value {
                    serde_json::Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                (key.clone(), text, structured)
            })
            .collect(),
        Some(other) => vec![("state.json".to_owned(), other.to_string(), true)],
    }
}

struct EventRow {
    when: String,
    what: String,
    kind: Option<String>,
}

/// The event tail as rows. A tool call writes two lines — `begin` with the tool, `end` with the
/// outcome — and the outcome replaces its call's first text instead of becoming a row that says
/// only "end", exactly as the HTML page merged them.
fn event_rows(events: &[serde_json::Value]) -> Vec<EventRow> {
    let mut rows: Vec<EventRow> = Vec::new();
    for event in events {
        if event.get("event").and_then(serde_json::Value::as_str) == Some("end") {
            if let Some(row) = rows.last_mut() {
                if row.kind.is_some() {
                    let ok = event
                        .get("ok")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false);
                    row.kind = Some(format!(" {}", if ok { "ok" } else { "failed" }));
                }
            }
            continue;
        }
        let when = event_time(event);
        let (what, kind) = if let Some(tool) = event.get("tool").and_then(serde_json::Value::as_str)
        {
            let kind = event
                .get("decision")
                .and_then(serde_json::Value::as_str)
                .or_else(|| event.get("event").and_then(serde_json::Value::as_str))
                .unwrap_or("");
            (tool.to_owned(), Some(format!(" {kind}")))
        } else {
            let what = event
                .get("event")
                .and_then(serde_json::Value::as_str)
                .or_else(|| event.get("kind").and_then(serde_json::Value::as_str))
                .map(str::to_owned)
                .unwrap_or_else(|| event.to_string());
            (what, None)
        };
        rows.push(EventRow { when, what, kind });
    }

    rows
}

fn event_time(event: &serde_json::Value) -> String {
    event
        .get("at_ms")
        .and_then(serde_json::Value::as_u64)
        // The page printed `at_ms || ts_ms`, so a zero `at_ms` is not a timestamp.
        .filter(|milliseconds| *milliseconds != 0)
        .or_else(|| event.get("ts_ms").and_then(serde_json::Value::as_u64))
        .map(|milliseconds| crate::store::format_utc(milliseconds / 1_000))
        .unwrap_or_default()
}

/// The audit's calls: one `begin` line and, when the window carries it, the `end` that closes it.
///
/// The audit writes two lines per call, `begin` and `end`, under one `id`. A call whose `end` is
/// outside the bounded window has no outcome; a call whose `begin` was outside it is not a call at
/// all and is not returned here. The workspace and the transcript both pair this way.
pub(crate) fn call_pairs(
    audit: &[serde_json::Value],
) -> Vec<(&serde_json::Value, Option<&serde_json::Value>)> {
    crate::activity_contract::call_pair_indices(audit)
        .into_iter()
        .map(|pair| (&audit[pair.begin], pair.end.map(|index| &audit[index])))
        .collect()
}

impl crate::activity_contract::CallPairLine for serde_json::Value {
    fn call_id(&self) -> Option<u64> {
        self.get("id").and_then(serde_json::Value::as_u64)
    }

    fn event_kind(&self) -> Option<&str> {
        self.get("event").and_then(serde_json::Value::as_str)
    }
}

/// The instant in this machine's timezone, or `None` when it is not a representable local time.
pub(crate) fn local_at(milliseconds: u64) -> Option<chrono::DateTime<Local>> {
    let milliseconds = i64::try_from(milliseconds).ok()?;
    Local.timestamp_millis_opt(milliseconds).single()
}

/// One moment as the page draws it: the machine's local clock, and the exact UTC instant for the
/// title. The workspace and the Updates section read the same clock; only the reader's timezone differs
/// from the audit's UTC spelling, which stays available on hover.
fn local_moment(milliseconds: u64) -> Option<(String, String)> {
    local_at(milliseconds).map(|at| {
        (
            at.format("%Y-%m-%d %H:%M:%S").to_string(),
            crate::store::format_utc(milliseconds / 1_000),
        )
    })
}

/// The text behind "Copy diagnostics": the HTML page built it from `/api/panel`; the page carries
/// the same facts already, so the server builds it once and the browser only copies it.
pub(super) fn diagnostics(facts: &PanelFacts) -> String {
    let mut lines = vec![
        "Summrise device diagnostics".to_owned(),
        format!(
            "version {}  channel {}  sha256 {}",
            facts.version,
            facts.channel,
            if facts.sha256.is_empty() {
                "unverified"
            } else {
                facts.sha256.as_str()
            }
        ),
        format!("pid {}", facts.pid),
        format!("data directory: {}", facts.data_dir),
    ];

    match facts
        .console_attempt
        .as_ref()
        .filter(|note| note.attempts > 0)
    {
        Some(note) => {
            let reason = if note.reason.is_empty() {
                "(no reason)"
            } else {
                note.reason.as_str()
            };
            lines.push(format!(
                "console link: retried after {} {} — {}",
                note.attempts,
                failure_noun(note.attempts),
                reason
            ));
        }
        None => lines.push("console link: no failed attempt recorded".to_owned()),
    }

    if let Some(verdict) = facts
        .state
        .as_ref()
        .and_then(|state| state.get("lastVerdict"))
    {
        if let Some(outcome) = verdict.get("outcome").and_then(serde_json::Value::as_str) {
            let detail = verdict
                .get("detail")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let timestamp = verdict
                .get("ts")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            lines.push(format!("last verdict: {outcome} {detail} at {timestamp}"));
        }
    }

    lines.push("recent events:".to_owned());
    let start = facts.events.len().saturating_sub(10);
    let mut last_tool_line: Option<usize> = None;
    for event in &facts.events[start..] {
        if event.get("event").and_then(serde_json::Value::as_str) == Some("end") {
            if let Some(line) = last_tool_line {
                let ok = event
                    .get("ok")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                lines[line].push_str(if ok { " → ok" } else { " → failed" });
            }
            continue;
        }
        let when = event_time(event);
        if let Some(tool) = event.get("tool").and_then(serde_json::Value::as_str) {
            let decision = event
                .get("decision")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            last_tool_line = Some(lines.len());
            lines.push(format!("  {when}  {tool} {decision}").trim_end().to_owned());
        } else {
            last_tool_line = None;
            let what = event
                .get("event")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| event.to_string());
            lines.push(format!("  {when}  {what}"));
        }
    }

    lines.join("\n")
}

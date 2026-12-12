//! The test-only render support of the activity document: the stylesheet and view script the
//! page ships, and the ledger and markup helpers its tests render with.
//!
//! Declared as `#[cfg(test)] mod render` by the parent, so none of this reaches the binary.


use super::*;

mod header;
mod ledger;
mod other;
mod script;
mod session;
mod transcript;

pub(crate) use header::*;
pub(crate) use ledger::*;
pub(crate) use other::*;
pub(crate) use script::*;
pub(crate) use session::*;
pub(crate) use transcript::*;

/// `GET /activity`: the session's document, server-rendered from the audited facts.
#[cfg(test)]
pub(crate) fn page(facts: &ActivityFacts) -> Markup {
    let rows = facts
        .audit
        .as_deref()
        .map(|audit| rows(audit, facts.now_ms, facts.boot))
        .unwrap_or_default();
    let page = page_of(&rows, None, MAX_ROWS, facts.boot, facts.truncated);
    let state = match (&facts.audit, page.rows.is_empty()) {
        (None, _) => "unreadable",
        (Some(_), true) => "empty",
        (Some(_), false) => "rows",
    };
    let counts = &page.counts;
    let turns = turns(&page.rows);
    let next = cursor_string(page.boot, page.next);
    let ledger = ledger(facts);
    let selected = selected_session(facts);
    // A `?session` the record does not know is named, not silently replaced by another session.
    let missing_session = facts
        .selected_session
        .as_deref()
        .filter(|_| selected.is_none());
    // A `?txn` the window does not hold is named, not silently replaced by another transaction.
    let missing_txn = facts
        .selected_txn
        .as_ref()
        .filter(|id| !ledger.groups.iter().any(|group| &group.id == *id));
    let other_session_txn = facts.selected_txn.as_ref().and_then(|id| {
        ledger
            .groups
            .iter()
            .find(|group| &group.id == id && group.session.is_some() && group.session != selected)
    });
    // The document's ledger is the selected session's; a group naming another session is not this
    // document's work (the rail links to it), and a group naming none is the secondary section's.
    let members: Vec<&LedgerGroup> = match &selected {
        Some(id) => ledger
            .groups
            .iter()
            .filter(|group| group.session.as_deref() == Some(id.as_str()))
            .collect(),
        None => Vec::new(),
    };
    let mut other: Vec<&LedgerGroup> = ledger
        .groups
        .iter()
        .filter(|group| group.session.is_none())
        .collect();
    // The selected session's four numbers. A machine with no session says no totals at all, and an
    // unreadable record has nothing to sum: it must not print zeros above its own honest line.
    let totals = match (&facts.audit, &selected) {
        (Some(_), Some(_)) => Some(session_totals(&members)),
        _ => None,
    };
    // The secondary section's own default entry: the working one, else the newest.
    other.sort_by(|left, right| {
        right
            .started_at_ms
            .cmp(&left.started_at_ms)
            .then_with(|| right.id.cmp(&left.id))
    });
    let session_expanded = expanded_id(facts, &members);
    let tallies = [
        ("runs", "Runs", counts.groups.runs),
        ("terminal", "Terminal", counts.groups.terminal),
        ("files", "Files", counts.groups.files),
        ("other", "Other", counts.groups.other),
    ];
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="summrise-panel" content=(facts.panel_token);
                title { "Summrise — operations" }
                style { (PreEscaped(summrise_ui::style(&format!("{STYLES}{}", panel::S5_DEVICE)))) }
            }
            body class="activity-page local-workspace" {
                (summrise_ui::device_navigation(summrise_ui::DevicePage::Activity, Markup::default()))
                div class="local-workspace-body" {
                header
                    class="activity-head local-topbar"
                    data-host=(facts.host)
                    data-version=(facts.version)
                    data-channel=(facts.channel)
                {
                    div class="activity-brand local-breadcrumb" {
                        span class="stem" data-text-role="meta" { "Local workspace" }
                        span aria-hidden="true" { "/" }
                        strong { "Activity" }
                    }
                    span
                        class="activity-pill"
                        title="This machine's own name, as the app reads it"
                    {
                        span class="dot" aria-hidden="true" {}
                        span class="host-name" { (facts.host) }
                    }
                    span class="spacer" {}
                    div class="activity-release" data-text-role="meta" {
                        span class="release-channel" { (facts.channel) }
                        " · "
                        span class="release-version" { (facts.version) }
                        " · "
                        span class="release-state" {
                            span class="dot" aria-hidden="true" {}
                            span id="activity-state" role="status" aria-live="polite" { (if facts.audit.is_some() { "live" } else { "stale · record unreadable" }) }
                        }
                        span id="activity-error" role="alert" hidden {}
                        button id="activity-reload" class="activity-reload" type="button" hidden { "Reload" }
                        " · "
                        a class="terminal-link" href="/panel#terminal" { "terminal ↗" }
                    }
                }
                main id="main" class="activity-main" tabindex="-1" {
                    div class="document" {
                        div class="local-task-layout" {
                        article class="local-primary" aria-label="Session work" {
                        div class="session-work" {
                        (goal_block(
                            facts,
                            selected.as_deref(),
                            missing_session,
                            totals.as_ref(),
                        ))
                        @if let Some(missing) = missing_txn {
                            p class="ledger-missing" data-missing-txn=(missing) {
                                b { "That transaction is not in this window." }
                                " No retained receipt, working record or audit row here names "
                                span class="mono" { (missing) }
                                ". It may have ended before this record's bound."
                            }
                        }
                        @if let Some(group) = other_session_txn {
                            @if let Some(session) = &group.session {
                                p class="ledger-missing" {
                                    "Transaction " (group.id) " belongs to session " (session) ". "
                                    a href=(format!("?session={session}&txn={}", group.id)) {
                                        "Open its session ledger."
                                    }
                                }
                            }
                        }
                        (session_ledger(
                            facts,
                            &members,
                            selected.as_deref(),
                            session_expanded.as_deref(),
                        ))
                        }
                        }
                        (ledger_rail(facts, selected.as_deref()))
                        }
                        (other_activity(facts, &other, &ledger.loose, selected.as_deref()))
                        details id="all-activity" class="transcript" {
                            summary {
                                "All activity on this machine — last " (AUDIT_LINES) " audit lines"
                            }
                            (machine_line(counts))
                            div class="activity-toolbar" {
                                @for (group, label, count) in tallies {
                                    span class="activity-count" data-group=(group) data-count=(count) {
                                        (label) " " b { (count) }
                                    }
                                }
                                span class="spacer" {}
                                select id="activity-filter" class="activity-filter" aria-label="Tool filter" {
                                    option value="all" { "All tools" }
                                    option value="runs" { "Runs" }
                                    option value="terminal" { "Terminal" }
                                    option value="files" { "Files" }
                                    option value="other" { "Other" }
                                }
                            }
                            div
                                id="feed"
                            class="activity-feed"
                            data-state=(state)
                            data-boot=(page.boot)
                            data-next=(next)
                            data-truncated[page.truncated]
                        {
                            @if state == "unreadable" {
                                p class="activity-none" {
                                    b { "The record is unreadable" }
                                    "The machine's audit could not be read."
                                }
                            } @else if state == "empty" {
                                p class="activity-none" {
                                    b { "Waiting for the AI to act" }
                                    "No call has been recorded on this machine."
                                }
                            } @else {
                                @if page.truncated {
                                    p class="activity-hint" {
                                        "The newest " (AUDIT_LINES) " lines; older calls are not shown."
                                    }
                                }
                                @for turn in &turns {
                                    section class="activity-turn" {
                                        p class="activity-turn-label" {
                                            time datetime=(turn.started) title=(turn.started) { (turn.label) }
                                        }
                                        @for row in &turn.rows {
                                            (row_markup(row))
                                        }
                                    }
                                }
                            }
                        }
                        }
                    }
                }
                footer class="activity-foot" data-text-role="meta" {
                    span { "the ledger is a fresh read · the call list polls every second" }
                    span class="ledger-window-note" {
                        "A line and its steps are the rows in this bounded window; a receipt's counts are the machine's totals for that transaction."
                    }
                    span class="spacer" {}
                    span { kbd { "f" } " follow" }
                    span { "loopback only" }
                }
                }
                script { (PreEscaped(VIEW_SCRIPT)) }
            }
        }
    }
}

//! The document's header and its rail: the goal title, the no-session line, the
//! machine-wide counts and the session selector.

use super::*;

/// The goal block: the document's title.
///
/// A session with a goal gets it as the title with its author; a session without
/// one says so in the body face; and a machine with no session says which absence it is — never a
/// transaction's purpose promoted to a goal. A selected session also gets its totals under the goal:
/// the numbers its own transactions, receipts and writes add up to, labelled as the session's so the
/// page cannot be read as repeating one transaction's counts at two scales.
#[cfg(test)]
pub(crate) fn goal_block(
    facts: &ActivityFacts,
    selected: Option<&str>,
    missing: Option<&str>,
    totals: Option<&SessionTotals>,
) -> Markup {
    let live = selected.and_then(|id| facts.sessions.iter().find(|session| session.id == id));
    let goal = live.and_then(|session| session.goal.as_deref());
    let state = if selected.is_none() {
        "no-session"
    } else if goal.is_some() {
        "set"
    } else if live.is_none() {
        "unavailable"
    } else {
        "none"
    };
    html! {
        section
            class="goal"
            data-goal=(state)
            data-session=[selected]
            data-missing-session=[missing]
        {
            @if state == "no-session" {
                (no_session_line(facts, missing))
            } @else if let Some(goal) = goal {
                p class="goal-label" { "GOAL OF THE SESSION" }
                h1 class="goal-title" { (goal) }
                p class="goal-meta" {
                    "Goal"
                    @if let Some(by) = live.and_then(|session| session.goal_by.as_deref()) {
                        " set by " (by)
                    }
                    @if let Some(session) = live {
                        " · " (session.kind) " " (session.id) " · "
                        (if session.alive { "live" } else { "not live" })
                        " · holder " (session.holder)
                    }
                }
                p class="goal-source" data-text-role="meta" { "An authored session goal; observed calls and receipt totals appear below." }
            } @else {
                h1 class="goal-title none" {
                    @if state == "unavailable" {
                        "The goal for this session is not retained."
                    } @else {
                        "No goal set for this session."
                    }
                }
                @if let Some(session) = live {
                    p class="goal-meta" {
                        (session.kind) " " (session.id) " · "
                        (if session.alive { "live" } else { "not live" })
                        " · holder " (session.holder)
                    }
                } @else if let Some(id) = selected {
                    p class="goal-meta" { "session " (id) " · not live" }
                }
            }
            @if let Some(totals) = totals {
                p
                    class="goal-totals"
                    title="calls, failures and refusals are the receipts' totals; files written are the successful `files.write` calls in this window."
                {
                    span class="goal-totals-label" { "Session totals" }
                    " — "
                    (count_noun(totals.transactions as u64, "transaction")) " · "
                    (count_noun(totals.calls, "call")) " · "
                    (count_noun(totals.failures, "failure")) " · "
                    (totals.refusals) " refused · "
                    (count_noun(totals.files_written as u64, "file")) " written"
                }
                p class="goal-source" data-text-role="meta" {
                    "Calls, failures and refusals are receipt totals; files written are successful writes observed in this window."
                }
            }
        }
    }
}
/// The four no-session states, each said: an unknown `?session`, an unreadable record, a record
/// with rows that names no session, and a machine where nothing has been run at all.
///
/// The statement is the document's `h1`, so the outline always starts with what the page is about —
/// the goal, or the honest reason there is none — and never with the ledger's `h2`.
#[cfg(test)]
pub(crate) fn no_session_line(facts: &ActivityFacts, missing: Option<&str>) -> Markup {
    let has_rows = facts
        .audit
        .as_deref()
        .is_some_and(|lines| !lines.is_empty());
    html! {
        @if let Some(id) = missing {
            h1 class="goal-missing" { "Session " (id) " is not in this record." }
        } @else if facts.audit.is_none() {
            h1 class="goal-none" { "The record is unreadable." }
            // The page has to say what it cannot know; the ledger cannot carry this sentence
            // because an unreadable record selects no session and draws no ledger.
            p class="goal-source" data-text-role="meta" {
                "The machine's audit could not be read, so this page cannot say what the session did."
            }
        } @else if has_rows {
            h1 class="goal-none" {
                "No session on this machine — the work in this record names no session."
            }
        } @else {
            h1 class="goal-none" { "No session on this machine — nothing has been run yet." }
        }
    }
}
/// The machine-wide counts as the header's quiet subtitle.
///
/// It is the `.activity-counts` box the view script updates, so the `data-count-*` attributes it
/// reads live here. They are on the two `<b>`s, not on the sentence: the script replaces the text of
/// the first `[data-count-total]`, and a whole-sentence element would lose its words.
#[cfg(test)]
pub(crate) fn machine_line(counts: &GroupCounts) -> Markup {
    html! {
        p
            class="activity-machine activity-counts"
            data-total=(counts.total)
            data-failed=(counts.failed)
            data-window=(format!("last {AUDIT_LINES}"))
            title=(format!(
                "These counts cover the newest {AUDIT_LINES} audit lines, not every call the page has appended."
            ))
        {
            "machine-wide · "
            a href="#all-activity" { "last " (AUDIT_LINES) " audit lines" }
            " · " b data-count-total=(counts.total) { (counts.total) }
            " " (plural_noun(counts.total as u64, "call"))
            " · " b data-count-failed=(counts.failed) { (counts.failed) }
            " failed"
        }
    }
}
/// The session selector: every session the record knows, linked by `?session=`, the claim/fact legend, and
/// the record's bound. The live sessions come first; an id only a ledger group names is still a
/// session the record can select, so it is listed too.
#[cfg(test)]
pub(crate) fn ledger_rail(facts: &ActivityFacts, selected: Option<&str>) -> Markup {
    let rows = facts.audit.as_ref().map(Vec::len).unwrap_or(0);
    let mut known: Vec<(&str, Option<&panel::SessionFacts>)> = Vec::new();
    for session in &facts.sessions {
        known.push((session.id.as_str(), Some(session)));
    }
    for txn in &facts.txns {
        if let Some(session) = txn.session.as_deref() {
            if !known.iter().any(|(id, _)| *id == session) {
                known.push((session, None));
            }
        }
    }
    html! {
        aside class="ledger-rail local-support" aria-label="Session navigation and sources" {
            h2 class="rail-label" { "Machine sessions" }
            div class="session-selector" {
            @if known.is_empty() {
                // An unreadable record has no session list to report; saying "none" there would
                // print an unknown as an absence. A record with rows but no session names none.
                @if facts.audit.is_none() {
                    p class="rail-none" { "The session list is unavailable — the record is unreadable." }
                } @else if rows > 0 {
                    p class="rail-none" { "No session is named in this record." }
                } @else {
                    p class="rail-none" { "No session on this machine." }
                }
            } @else {
                @for (id, session) in &known {
                    @let live = session.is_some_and(|session| session.alive);
                    div class="rail-session" data-session=(id) {
                        span
                            class=(if live { "session-dot live" } else { "session-dot" })
                            aria-hidden="true"
                        {}
                        span class="rail-session-name" {
                            a
                                href=(format!("?session={id}"))
                                aria-current=[(Some(*id) == selected).then_some("page")]
                            {
                                @if let Some(session) = session {
                                    (session.kind) " " (id)
                                } @else {
                                    (id)
                                }
                            }
                        }
                        span class="rail-holder" {
                            @if let Some(session) = session {
                                (session.holder)
                            } @else {
                                "not live"
                            }
                        }
                    }
                }
            }
            }
            details class="record-guide" {
            summary { "How to read this record" }
            h3 class="rail-label" { "Sources and provenance" }
            p class="rail-legend" {
                span class="legend-swatch claim" aria-hidden="true" {}
                "claim — what the AI says it is doing"
            }
            p class="rail-legend" {
                span class="legend-swatch fact" aria-hidden="true" {}
                "fact — what the machine observed"
            }
            p class="rail-note" {
                "A transaction is one piece of work. Its receipt compares the claim with the facts; it never rewrites them."
            }
            h3 class="rail-label" { "The record" }
            p class="rail-record" data-record-rows=(rows) {
                (count_noun(rows as u64, "row")) " in this bounded tail"
            }
            p class="rail-note" {
                "The newest " (AUDIT_LINES) " audit lines. Older rows are not retained on this page."
                @if facts.truncated { " The tail is cut; older rows exist." }
            }
            p class="rail-note" {
                "A purpose and goal are authored claims; every step is a row the machine wrote."
            }
            }
        }
    }
}

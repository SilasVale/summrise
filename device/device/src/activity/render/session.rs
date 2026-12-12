//! The selected session's ledger: one entry per transaction, its state, receipt link,
//! observed work and expanded spread.

use super::*;

/// The state word the ledger's chip carries. A transaction without a retained receipt may not know
/// its ending: the word lived in the receipt, so the chip says `unknown`.
#[cfg(test)]
pub(crate) fn ledger_state(group: &LedgerGroup) -> &str {
    if !group.retained || group.state.is_empty() {
        "unknown"
    } else {
        &group.state
    }
}
/// The receipt link's target: the transaction, and the session the document is about when one is
/// selected. Without the session, reloading re-runs [`selected_session`] and can land on another
/// session's document, so the named transaction would be neither drawn nor said to be missing.
#[cfg(test)]
pub(crate) fn receipt_href(txn: &str, selected: Option<&str>) -> String {
    match selected {
        Some(session) => format!("?session={session}&txn={txn}"),
        None => format!("?txn={txn}"),
    }
}
/// One transaction's line and keyboard-accessible evidence. `selected` keeps receipt links in
/// the same session; an explicit receipt deep link reveals that entry's evidence.
#[cfg(test)]
pub(crate) fn ledger_entry(
    group: &LedgerGroup,
    expanded: bool,
    selected: Option<&str>,
    reveal: bool,
    panel_token: &str,
) -> Markup {
    let state = ledger_state(group);
    let state_class = format!("chip ledger-chip state-{state}");
    let failures = if group.retained {
        group.failures
    } else {
        group.window_failures as u64
    };
    let refusals = if group.retained {
        group.refusals
    } else {
        group.window_refusals as u64
    };
    html! {
        article
            class="ledger-entry"
            data-txn=(group.id)
            data-expanded=(if expanded { "true" } else { "false" })
            data-state=(state)
            data-retained=(if group.retained { "true" } else { "false" })
        {
            div class="ledger-line" {
                time class="ledger-time" datetime=(group.started_utc()) title=(group.started_utc()) { (group.start_time()) }
                @if expanded {
                    h2 class="ledger-purpose" { (group.purpose_or_unknown()) }
                } @else {
                    span class="ledger-purpose" { (group.purpose_or_unknown()) }
                }
                span class=(state_class) { (state) }
                span class="ledger-spark" aria-hidden="true" {
                    @for step in &group.steps { i class=(step.spark_class()) {} }
                }
                span class="ledger-meta" {
                    @if group.retained {
                        (group.duration_text()) " · " (count_noun(group.calls, "call")) " · "
                        (count_noun(failures, "failure")) " · " (refusals) " refused · "
                        a class="ledger-receipt-link" href=(receipt_href(&group.id, selected)) { "receipt →" }
                    } @else {
                        (count_noun(group.window_calls as u64, "call"))
                        " in this window · receipt not retained · "
                        a class="ledger-receipt-link" href=(receipt_href(&group.id, selected)) { "Open recorded work →" }
                    }
                }
            }
            @if expanded && refusals > 0 {
                // A refusal is not a call that ran and failed: name it, and say why its count is
                // separate, instead of printing a failure number beside it.
                p class="current-refusal" {
                    (count_noun(refusals, "refusal")) " recorded for this work. A refused call never reaches the command."
                }
            }
            @if expanded {
                (work_observation(group))
            }
            details class="work-evidence" open[reveal] {
                summary { "Evidence — Said, Did, Left" }
                @if !expanded { (work_observation(group)) }
                (ledger_spread(group))
            }
            @if group.retained && group.is_working() {
                (panel::txn_abort_form(&group.id, panel_token))
            }
        }
    }
}
/// Display the existing Rust effects and counts without interpreting generic success as proof.
///
/// The window counts are printed only when they are not the same numbers the entry's summary line
/// already carries: a receipt's totals and the rows in the bounded window can differ, and then the
/// difference is what a reader must see. When they agree the repeated line only restated the
/// summary at a third scale, so it is left out. A group without a receipt has no totals to compare:
/// its summary line already says "<n> calls in this window", so only observed failures/refusals —
/// which the summary cannot carry — earn the line.
#[cfg(test)]
pub(crate) fn work_observation(group: &LedgerGroup) -> Markup {
    let counted = effects(&group.steps);
    let window_differs = group.window_calls as u64 != group.calls
        || group.window_failures as u64 != group.failures
        || group.window_refusals as u64 != group.refusals;
    let window_shows_what_the_summary_cannot =
        !group.retained && (group.window_failures > 0 || group.window_refusals > 0);
    let show_window_counts = if group.retained {
        window_differs
    } else {
        window_shows_what_the_summary_cannot
    };
    html! {
        div class="work-observation" {
            p class="effects-label" { "Observed in this work" }
            p class="effects"
                data-effects=(format!("files:{} processes:{} ports:{} windows:{}", counted.files_written, counted.processes_run, counted.ports, counted.windows))
                title="counted from the calls shown in this window"
            {
                "files " (counted.files_written) " written · processes " (counted.processes_run)
                @if counted.processes_unknown > 0 {
                    " confirmed run (" (counted.processes_unknown) " execution" (if counted.processes_unknown == 1 { "" } else { "s" }) " unknown)"
                } @else { " run" }
                " · forwarding rules recorded " (counted.ports) " · windows " (counted.windows)
            }
            @if let Some(step) = group.steps.last() {
                p class="observed" {
                    "Latest observation: " (step.time) " · " (step.tool) " · " (step.status)
                    @if !step.outcome.is_empty() { " · " (step.outcome) }
                }
            }
            @if show_window_counts {
                p class="observed" {
                    "Observed in this window: " (count_noun(group.window_calls as u64, "call")) " · "
                    (count_noun(group.window_failures as u64, "failure")) " · " (group.window_refusals) " refused"
                }
            }
        }
    }
}
/// The expanded entry: Said (the claim), Did (the observed rows), Left (the receipt or its absence).
#[cfg(test)]
pub(crate) fn ledger_spread(group: &LedgerGroup) -> Markup {
    html! {
        div class="ledger-spread" {
            section class="said" {
                h3 class="ledger-col-label" { "Said" }
                p class="claim-text" { "“" (group.purpose_or_unknown()) "”" }
                p class="claim-by" {
                    "Declared purpose by "
                    @if group.author.is_empty() {
                        "author not retained"
                    } @else {
                        (group.author)
                    }
                    " · "
                    time datetime=(group.started_utc()) title=(group.started_utc()) {
                        (group.start_time())
                    }
                }
                p class="claim-note" { "An authored purpose, shown in the author's own words." }
            }
            section class="did" {
                h3 class="ledger-col-label" { "Did" }
                @if group.steps.is_empty() {
                    p class="ledger-none" { "No call in this window is tagged with this transaction." }
                } @else {
                    div class="ledger-steps" {
                        @for step in &group.steps {
                            div
                                class="step"
                                data-kind=(if step.unknown { "unknown" } else { "fact" })
                                data-status=(step.status)
                            {
                                div class="step-tool" { (step.tool) }
                                @if !step.args.is_empty() {
                                    div class="step-args" { (step.args) }
                                }
                                div class="step-outcome" {
                                    @if step.status == "running" {
                                        "running"
                                    } @else if step.outcome.is_empty() {
                                        (step.status)
                                    } @else {
                                        (step.status) " · " (step.outcome)
                                    }
                                    " · " (duration_text(step.duration_ms))
                                }
                            }
                        }
                    }
                }
            }
            section class="left" {
                h3 class="ledger-col-label" { "Left" }
                @if !group.retained {
                    div class="receipt" {
                        div class="receipt-big" { "receipt not retained" }
                        p class="receipt-dim" {
                            "This transaction's calls are still in the audit, but this process holds no receipt for it (it ended before a restart, or the receipt was evicted)."
                        }
                        @if group.window_calls > 0 {
                            p class="receipt-clear" {
                                (count_noun(group.window_calls as u64, "call")) " in this window"
                                @if group.window_failures > 0 {
                                    span class="receipt-alert" {
                                        " · " (count_noun(group.window_failures as u64, "failure"))
                                    }
                                }
                            }
                        }
                    }
                } @else if group.is_working() {
                    div class="receipt" {
                        div class="receipt-big" { "No receipt yet." }
                        p class="receipt-dim" {
                            "The transaction is still working. Nothing is closed on the page until the AI commits or aborts."
                        }
                        @if group.failures > 0 || group.refusals > 0 {
                            p class="receipt-pending" {
                                (count_noun(group.failures, "failure"))
                                " so far · " (group.refusals) " refused"
                            }
                        } @else {
                            // A zero is not a warning: a clean working transaction reads calm.
                            p class="receipt-clear" { "No failures or refusals so far." }
                        }
                    }
                } @else {
                    div class="receipt" data-state=(state_name_for_receipt(group)) {
                        // The receipt's two parts: what the transaction declared, and what the
                        // device observed. The hint below compares them and adds no fact of its own.
                        p class="receipt-declared" {
                            span class="receipt-label" { "Declared" }
                            span class="receipt-big" {
                                @if group.state == "committed" { "Committed." } @else { "Aborted." }
                            }
                        }
                        @if let Some(reason) = &group.reason {
                            p class="receipt-reason" { "Reason: " (reason) }
                        }
                        p class="receipt-observed" {
                            span class="receipt-label" { "Observed" }
                            span class="receipt-summary" {
                                (count_noun(group.calls, "call")) " · "
                                (count_noun(group.failures, "failure")) " · "
                                (group.refusals) " refused · " (group.duration_text())
                            }
                        }
                        @if let Some(sentence) = drift(&group.reading()) {
                            p class="receipt-drift" {
                                span class="receipt-drift-label" { "drift" }
                                " " (sentence)
                            }
                        }
                        p class="receipt-dim" {
                            "Committed and Aborted are the author's declarations, not a verdict on the session goal. The counts are the machine's totals for the transaction; the steps beside them are the rows in this window."
                        }
                    }
                }
            }
        }
    }
}
/// The receipt's data attribute: the declared ending, never a verdict.
#[cfg(test)]
pub(crate) fn state_name_for_receipt(group: &LedgerGroup) -> &'static str {
    if group.state == "committed" {
        "committed"
    } else if group.state == "aborted" {
        "aborted"
    } else {
        "unknown"
    }
}
/// The document's ledger: only the selected session's transactions, newest first, the working one
/// (else the newest) expanded. Everything else the machine did is secondary and lives in
/// [`other_activity`]; it is never interleaved here.
#[cfg(test)]
pub(crate) fn session_ledger(
    facts: &ActivityFacts,
    members: &[&LedgerGroup],
    selected: Option<&str>,
    expanded: Option<&str>,
) -> Markup {
    let Some(id) = selected else {
        return html! {};
    };
    let state = match (&facts.audit, members.is_empty()) {
        (None, _) => "unreadable",
        (Some(_), true) => "empty",
        (Some(_), false) => "rows",
    };
    let earlier: Vec<_> = members
        .iter()
        .filter(|group| expanded != Some(group.id.as_str()))
        .collect();
    let failures: u64 = earlier
        .iter()
        .map(|group| {
            if group.retained {
                group.failures
            } else {
                group.window_failures as u64
            }
        })
        .sum();
    html! {
        section id="ledger" class="ledger" data-state=(state) data-session=(id) data-transactions=(members.len()) {
            // A section label, not a run-on sentence: the session and its holder are stated once in
            // the goal meta, and "current work" is false for a committed or aborted transaction.
            h2 class="ledger-group-head" { "Transactions" }
            @if state == "unreadable" {
                p class="ledger-empty" {
                    b { "The record is unreadable." }
                    " The device's audit could not be read, so this page cannot say what the session did."
                }
            } @else if members.is_empty() {
                p class="ledger-empty" { "No transaction recorded for this session yet." }
            } @else {
                @for group in members.iter().filter(|group| expanded == Some(group.id.as_str())) {
                    (ledger_entry(group, true, Some(id), facts.selected_txn.as_deref() == Some(group.id.as_str()), &facts.panel_token))
                }
                @if !earlier.is_empty() {
                    details class="work-history" data-transactions=(earlier.len()) data-failures=(failures) {
                        summary { "Earlier work · " (count_noun(earlier.len() as u64, "transaction")) " · " (count_noun(failures, "failure")) }
                        @for group in earlier { (ledger_entry(group, false, Some(id), false, &facts.panel_token)) }
                    }
                }
            }
        }
    }
}

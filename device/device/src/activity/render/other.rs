//! The other work on this machine: untransacted rows and the collapsed secondary section.

use super::*;

/// One row that rode no transaction: shown, and counted as unknown when this build cannot place it.
#[cfg(test)]
pub(crate) fn loose_row(step: &LedgerStep) -> Markup {
    html! {
        div
            class="ledger-unknown-row"
            data-kind=(if step.unknown { "unknown" } else { "fact" })
            data-status=(step.status)
        {
            time class="ledger-time" datetime=(crate::store::format_utc(step.at_ms / 1_000)) {
                (step.time)
            }
            span class="ledger-tool" { (step.tool) }
            @if !step.args.is_empty() {
                span class="ledger-args" { (step.args) }
            }
            span class="ledger-outcome" { (step.status) }
        }
    }
}
/// The other work on this machine — the device-scope transactions, the unreceipted transactions
/// whose scope is unknown, and the rows with no transaction. Collapsed,
/// because it is not the session's ledger; the summary says how much it holds so a reader decides.
#[cfg(test)]
pub(crate) fn other_activity(
    facts: &ActivityFacts,
    groups: &[&LedgerGroup],
    loose: &[LedgerStep],
    selected: Option<&str>,
) -> Markup {
    // Device-scope records this process still holds are the machine's work. An orphan read only
    // from the audit may have been session-scoped, so it is not guessed into the machine group.
    let machine: Vec<&LedgerGroup> = groups
        .iter()
        .filter(|group| group.retained)
        .copied()
        .collect();
    let unscoped: Vec<&LedgerGroup> = groups
        .iter()
        .filter(|group| !group.retained)
        .copied()
        .collect();
    let transactions = machine.len() + unscoped.len();
    if transactions == 0 && loose.is_empty() {
        return html! {};
    }
    let loose_unknown = loose.iter().filter(|step| step.unknown).count();
    let unknown = loose_unknown
        + machine
            .iter()
            .chain(unscoped.iter())
            .flat_map(|group| group.steps.iter())
            .filter(|step| step.unknown)
            .count();
    let expanded = expanded_id(facts, groups);
    // A `?txn` link into this section opens it: the page it reloads must show the entry it named.
    let opened = facts
        .selected_txn
        .as_deref()
        .is_some_and(|id| transactions > 0 && groups.iter().any(|group| group.id == id));
    let mut summary = String::from("Other activity on this machine");
    if transactions > 0 {
        summary.push_str(" · ");
        summary.push_str(&count_noun(transactions as u64, "transaction"));
    }
    if !loose.is_empty() {
        summary.push_str(" · ");
        summary.push_str(&count_noun(loose.len() as u64, "row"));
        summary.push_str(" with no transaction");
    }
    html! {
        details
            class="older-activity"
            data-group="older"
            data-transactions=(transactions)
            data-unknown=(unknown)
            open[opened]
        {
            summary { (summary) }
            p class="older-why" {
                "Not this session’s ledger: machine-scope work belongs to the console, the panel"
                " or the install door. Rows with no transaction may be session creation, exempt calls,"
                " pre-dispatch refusals or older records."
            }
            @if !machine.is_empty() {
                section class="ledger-machine" data-group="machine" {
                    h2 class="ledger-group-head" { "Machine" }
                    // The note is its own line: an inline span after a heading concatenates into
                    // one run-on sentence ("Machine the console, the panel…").
                    p class="ledger-group-note" {
                        "The console, the panel, the install door — and receipts from before this rule."
                    }
                    @for group in &machine {
                        (ledger_entry(group, expanded.as_deref() == Some(group.id.as_str()), selected, facts.selected_txn.as_deref() == Some(group.id.as_str()), &facts.panel_token))
                    }
                }
            }
            @if !unscoped.is_empty() {
                section class="ledger-unscoped" data-group="unscoped" {
                    h2 class="ledger-group-head" { "No session recorded" }
                    p class="ledger-group-note" { "The audit kept the work, not its scope." }
                    p class="ledger-note" {
                        "These transactions cannot say whether they worked on a session or on the machine: the receipt that carried the scope is not retained."
                    }
                    @for group in &unscoped {
                        (ledger_entry(group, expanded.as_deref() == Some(group.id.as_str()), selected, facts.selected_txn.as_deref() == Some(group.id.as_str()), &facts.panel_token))
                    }
                }
            }
            @if !loose.is_empty() {
                section class="ledger-unattributed" data-unknown=(loose_unknown) {
                    h3 { "Rows with no transaction · " (count_noun(loose.len() as u64, "row")) }
                    p class="ledger-note" {
                        "A row whose record carries no `txn` is not guessed into a transaction. An unclassifiable row is drawn as unknown and counted, never dropped."
                    }
                    @for step in loose {
                        (loose_row(step))
                    }
                }
            }
        }
    }
}

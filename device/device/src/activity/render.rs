//! The test-only render support of the activity document: the stylesheet and view script the
//! page ships, and the ledger and markup helpers its tests render with.
//!
//! Declared as `#[cfg(test)] mod render` by the parent, so none of this reaches the binary.

use super::*;

mod ledger;
mod script;

pub(crate) use ledger::*;
pub(crate) use script::*;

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

/// One row, drawn from the facts [`rows`] computed. Every interpolation is escaped by `maud`.
#[cfg(test)]
pub(crate) fn row_markup(row: &ActivityRow) -> Markup {
    let class = format!("activity-row status-{}", row.status);
    let glyph_class = format!("activity-glyph status-{}", row.status);
    let status_class = format!("chip status-{}", row.status);
    let decision_class = format!("chip decision-{}", row.decision);
    let glyph = if row.running {
        "\u{2026}"
    } else if row.failed {
        "\u{2717}"
    } else {
        "\u{2713}"
    };

    html! {
        article
            class=(class)
            data-id=(row.id)
            data-seq=(row.seq)
            data-group=(row.group)
            data-status=(row.status)
            data-started=(row.at_ms)
            data-end-seq=(row.end_seq.map_or_else(|| "null".to_owned(), |seq| seq.to_string()))
        {
            div class="activity-line" {
                span class=(glyph_class) aria-hidden="true" { (glyph) }
                span class="activity-tool" { (row.tool) }
                @if !row.verb.is_empty() {
                    span class="activity-verb" { (row.verb) }
                }
                @if !row.decision.is_empty() {
                    span class=(decision_class) { (row.decision) }
                }
                span class=(status_class) { (row.status) }
                @if !row.args.is_empty() {
                    span class="activity-args" { (row.args) }
                }
                @if !row.outcome.is_empty() {
                    span class="chip outcome" { (row.outcome) }
                }
                span class="activity-duration" { (duration_text(row.duration_ms)) }
                time class="activity-time" datetime=(row.started) title=(row.started) {
                    (row.time)
                }
            }
            div class="activity-detail" {
                dl class="activity-kv" {
                    dt { "call" }
                    dd { "#" (row.id) }
                    dt { "decision" }
                    dd {
                        @if row.decision.is_empty() { "—" } @else { (row.decision) }
                    }
                    dt { "duration" }
                    dd class="activity-detail-duration" { (duration_text(row.duration_ms)) }
                    dt { "outcome" }
                    dd {
                        @if row.running { "running" } @else { (row.status) }
                        @if !row.outcome.is_empty() { " · " (row.outcome) }
                    }
                    @if !row.caller.is_empty() {
                        dt { "via" }
                        dd { (row.caller) }
                    }
                    @if !row.error.is_empty() {
                        dt { "error" }
                        dd { (row.error) }
                    }
                    @if !row.session.is_empty() {
                        dt { "session" }
                        dd { (row.session) }
                    }
                }
                @if !row.run_id.is_empty() {
                    details class="activity-run" data-run=(row.run_id) {
                        summary { "Run " (row.run_id) }
                        div class="activity-run-body" {}
                    }
                }
            }
        }
    }
}

/// A duration the way both Rust pages print it: milliseconds under a second, else seconds.
#[cfg(test)]
pub(crate) fn duration_text(duration_ms: u64) -> String {
    if duration_ms < 1_000 {
        format!("{duration_ms}ms")
    } else {
        format!("{:.1}s", duration_ms as f64 / 1_000.0)
    }
}

//! The ledger model the activity document is built from: turns, transactions, receipts and
//! their totals.

use super::*;

/// The rows of one turn, oldest first.
#[cfg(test)]
pub(crate) struct Turn<'a> {
    pub(crate) label: &'a str,
    pub(crate) started: &'a str,
    pub(crate) rows: Vec<&'a ActivityRow>,
}

#[cfg(test)]
pub(crate) fn turns(rows: &[ActivityRow]) -> Vec<Turn<'_>> {
    let mut turns: Vec<Turn<'_>> = Vec::new();
    for row in rows {
        if row.turn || turns.is_empty() {
            turns.push(Turn {
                label: &row.turn_label,
                started: &row.started,
                rows: Vec::new(),
            });
        }
        if let Some(turn) = turns.last_mut() {
            turn.rows.push(row);
        }
    }

    turns
}

/// One observed call inside a ledger entry. It is the row the page draws, never a summary.
#[derive(Clone, Debug)]
#[cfg(test)]
pub(crate) struct LedgerStep {
    pub(crate) tool: String,
    pub(crate) args: String,
    pub(crate) outcome: String,
    pub(crate) status: String,
    pub(crate) duration_ms: u64,
    pub(crate) at_ms: u64,
    pub(crate) time: String,
    /// A policy refusal, or a legacy non-process capability refusal. An ambiguous historical
    /// `runs.exec` refusal does not establish a policy refusal or whether a process ran.
    pub(crate) refused: bool,
    pub(crate) process: ProcessExecution,
    pub(crate) unknown: bool,
}

#[derive(Clone, Copy, Debug)]
#[cfg(test)]
pub(crate) enum ProcessExecution {
    Ran,
    NotRun,
    Unknown,
}

#[cfg(test)]
impl LedgerStep {
    pub(crate) fn spark_class(&self) -> &'static str {
        match self.status.as_str() {
            "failed" => "bad",
            "running" => "work",
            _ => "ok",
        }
    }
}

/// One transaction, as the record can answer it: the claim (purpose and author), the calls the
/// bounded window observed, and the receipt the device still holds.
#[derive(Clone, Debug)]
#[cfg(test)]
pub(crate) struct LedgerGroup {
    pub(crate) id: String,
    pub(crate) purpose: String,
    pub(crate) author: String,
    pub(crate) session: Option<String>,
    pub(crate) state: String,
    pub(crate) reason: Option<String>,
    pub(crate) retained: bool,
    pub(crate) started_at_ms: u64,
    pub(crate) duration_ms: u64,
    pub(crate) calls: u64,
    pub(crate) failures: u64,
    pub(crate) refusals: u64,
    pub(crate) steps: Vec<LedgerStep>,
    pub(crate) window_calls: usize,
    pub(crate) window_failures: usize,
    pub(crate) window_refusals: usize,
}

#[cfg(test)]
impl LedgerGroup {
    pub(crate) fn purpose_or_unknown(&self) -> &str {
        if self.purpose.is_empty() {
            "(purpose not retained)"
        } else {
            &self.purpose
        }
    }

    pub(crate) fn start_time(&self) -> String {
        panel::local_at(self.started_at_ms)
            .map(|at| at.format("%H:%M").to_string())
            .unwrap_or_default()
    }

    pub(crate) fn started_utc(&self) -> String {
        crate::store::format_utc(self.started_at_ms / 1_000)
    }

    pub(crate) fn duration_text(&self) -> String {
        duration_text(self.duration_ms)
    }

    pub(crate) fn is_working(&self) -> bool {
        self.state == "working"
    }

    /// The receipt as the drift rule may read it: the declared ending and the device's own counts.
    ///
    /// A receipt this process does not hold declared no ending, so `retained` travels with the
    /// reading and the rule returns no sentence for it.
    pub(crate) fn reading(&self) -> ReceiptReading<'_> {
        ReceiptReading {
            state: &self.state,
            calls: self.calls,
            failures: self.failures,
            refusals: self.refusals,
            retained: self.retained,
        }
    }
}

/// What the drift sentence may read: the declared ending and the device's own counts.
///
/// The receipt also carries a purpose, a reason and the goals at its two ends. Those are text its
/// author wrote, and the sentence is arithmetic over what the device observed, so they are not on
/// this type: there is nothing here for a later edit to read. `reason` is drawn beside the receipt
/// in its own words and is never reworded into the hint.
#[derive(Clone, Copy, Debug)]
#[cfg(test)]
pub(crate) struct ReceiptReading<'a> {
    pub(crate) state: &'a str,
    pub(crate) calls: u64,
    pub(crate) failures: u64,
    pub(crate) refusals: u64,
    /// Whether this process still holds the receipt. An orphan declared no ending to compare.
    pub(crate) retained: bool,
}

/// The one drift rule: the declared ending against the calls the device observed.
///
/// `None` is the normal case — a clean commit, a working transaction, an abort over a failure or a
/// refusal, and a receipt this process no longer holds. The sentence names the ending and counts
/// only the side that disagrees; it never repeats the receipt's total and never says what the
/// author meant.
#[cfg(test)]
pub(crate) fn drift(group: &ReceiptReading<'_>) -> Option<String> {
    if !group.retained {
        return None;
    }
    match group.state {
        "committed" if group.failures > 0 => Some(format!(
            "Committed over {}.",
            call_noun(group.failures, "failed")
        )),
        "committed" if group.refusals > 0 => Some(format!(
            "Committed over {}.",
            call_noun(group.refusals, "refused")
        )),
        "aborted" if group.failures == 0 && group.refusals == 0 && group.calls > 0 => {
            Some(format!(
                "Aborted after {} — the ending is the author's, not the record's.",
                call_noun(group.calls, "clean")
            ))
        }
        "committed" | "aborted" if group.calls == 0 => {
            Some("Ended with no calls recorded.".to_owned())
        }
        _ => None,
    }
}

/// `1 failed call`, `2 failed calls`: the drift sentence's adjective travels with the noun.
#[cfg(test)]
pub(crate) fn call_noun(count: u64, adjective: &str) -> String {
    count_noun(count, &format!("{adjective} call"))
}

/// The ledger's answer from one read: the transaction groups and the rows that rode no
/// transaction. An unclassifiable row stays visible in the section that draws it, counted there.
#[cfg(test)]
pub(crate) struct Ledger {
    pub(crate) groups: Vec<LedgerGroup>,
    pub(crate) loose: Vec<LedgerStep>,
}

/// Build the ledger from the registry's transactions and the audit's rows.
///
/// **The receipt is the registry's record, and the row's `txn` field is the only grouping.** A
/// transaction the registry still holds carries its counts and its declared ending; one it does not
/// (a restart, or eviction past the retention window) is still drawn from the audit, but the page
/// says its receipt is not retained and invents neither counts nor an outcome. Its claim is the one
/// `http::txn_facts` joined from the transaction's own `txn.begin` row in this tail, so a purpose is
/// shown only when the record still holds it — an absent one says so. A call whose row carries no
/// txn is not guessed into a transaction: it is drawn under "Rows with no transaction".
#[cfg(test)]
pub(crate) fn ledger(facts: &ActivityFacts) -> Ledger {
    use std::collections::BTreeMap;

    let audit = facts.audit.as_deref().unwrap_or(&[]);
    let mut groups: BTreeMap<String, LedgerGroup> = BTreeMap::new();
    for fact in &facts.txns {
        groups.insert(
            fact.id.clone(),
            LedgerGroup {
                id: fact.id.clone(),
                purpose: fact.purpose.clone(),
                author: fact.author.clone(),
                session: fact.session.clone(),
                state: fact.state.clone(),
                reason: fact.reason.clone(),
                retained: fact.retained,
                started_at_ms: fact.started_at_ms,
                duration_ms: fact.duration_ms,
                calls: fact.calls,
                failures: fact.failures,
                refusals: fact.refusals,
                steps: Vec::new(),
                window_calls: 0,
                window_failures: 0,
                window_refusals: 0,
            },
        );
    }

    let mut loose = Vec::new();
    for (begin, end) in panel::call_pairs(audit) {
        let tool = begin
            .get("tool")
            .and_then(Value::as_str)
            .filter(|tool| !tool.is_empty())
            .unwrap_or("unknown");
        let row_txn = begin
            .get("txn")
            .or_else(|| end.and_then(|end| end.get("txn")))
            .and_then(Value::as_str)
            .filter(|txn| !txn.is_empty());
        let step = ledger_step(tool, begin, end, facts.now_ms);
        // The declaration itself is not a step of the work; its call rows still carry the txn.
        if tool.starts_with("txn.") {
            continue;
        }
        match row_txn.and_then(|id| groups.get_mut(id)) {
            Some(group) => {
                if step.status == "failed" {
                    group.window_failures += 1;
                    if step.refused {
                        group.window_refusals += 1;
                    }
                }
                group.window_calls += 1;
                group.steps.push(step);
            }
            None => loose.push(step),
        }
    }

    let mut groups: Vec<LedgerGroup> = groups.into_values().collect();
    groups.sort_by(|left, right| {
        right
            .started_at_ms
            .cmp(&left.started_at_ms)
            .then_with(|| right.id.cmp(&left.id))
    });

    Ledger { groups, loose }
}

/// One call pair as a ledger step, with the audit's own outcome and duration.
#[cfg(test)]
pub(crate) fn ledger_step(
    tool: &str,
    begin: &Value,
    end: Option<&Value>,
    now_ms: u64,
) -> LedgerStep {
    let at_ms = begin.get("ts_ms").and_then(Value::as_u64).unwrap_or(0);
    // Policy denies and unanswered approvals never dispatch. A parser failure also never starts a
    // process, but is an admitted failure rather than a policy refusal. Older runs used `refused`
    // for both spawn errors and executed failures, so their execution must remain unknown.
    let decision = begin.get("decision").and_then(Value::as_str);
    let denied = matches!(decision, Some("deny" | "ask"));
    let error_kind = end.map(|end| text(end, "error_kind")).unwrap_or_default();
    let process = if tool != "runs.exec" || denied {
        ProcessExecution::NotRun
    } else {
        match end {
            Some(end) if end.get("ok").and_then(Value::as_bool) == Some(true) => {
                ProcessExecution::Ran
            }
            Some(_) => match error_kind.as_str() {
                "executed_failure" => ProcessExecution::Ran,
                "arguments" | "run_not_started" | "approval_required" => ProcessExecution::NotRun,
                _ => ProcessExecution::Unknown,
            },
            None if decision == Some("allow") => ProcessExecution::Ran,
            None => ProcessExecution::Unknown,
        }
    };
    let (status, duration_ms, outcome, refused) = match end {
        Some(end) => {
            let ok = end.get("ok").and_then(Value::as_bool).unwrap_or(false);
            let end_ms = end.get("ts_ms").and_then(Value::as_u64).unwrap_or(at_ms);
            (
                if ok { "ok" } else { "failed" },
                end_ms.saturating_sub(at_ms),
                text(end, "outcome"),
                denied || (!ok && error_kind == "refused" && tool != "runs.exec"),
            )
        }
        None => (
            "running",
            now_ms.saturating_sub(at_ms),
            String::new(),
            denied,
        ),
    };
    let action = text(begin, "args");
    let action = action
        .split_whitespace()
        .find_map(|part| part.strip_prefix("action="))
        .unwrap_or("");
    let event = begin
        .get("event")
        .and_then(Value::as_str)
        .unwrap_or("begin");
    let kind = summrise_core::RowKind::of_row(tool, Some(action), event);

    LedgerStep {
        tool: tool.to_owned(),
        args: text(begin, "args"),
        outcome,
        status: status.to_owned(),
        duration_ms,
        at_ms,
        time: panel::local_at(at_ms)
            .map(|at| at.format("%H:%M:%S").to_string())
            .unwrap_or_default(),
        refused,
        process,
        unknown: kind == summrise_core::RowKind::Unknown,
    }
}

/// The ledger's one expanded entry: `?txn` when it is among `groups`, else the working transaction,
/// else the newest. A `?txn` the given groups do not hold expands nothing: a stale link must not
/// show another transaction as if it were the named one.
#[cfg(test)]
pub(crate) fn expanded_id(facts: &ActivityFacts, groups: &[&LedgerGroup]) -> Option<String> {
    if let Some(selected) = &facts.selected_txn {
        return groups
            .iter()
            .any(|group| &group.id == selected)
            .then(|| selected.clone());
    }
    groups
        .iter()
        .find(|group| group.is_working())
        .or_else(|| groups.first())
        .map(|group| group.id.clone())
}

/// The session the document is about: the query's when the record knows it, else the live session
/// with an open transaction, else the newest live session, else the newest session the ledger names.
///
/// One rule, five steps. A `?session` the record does not know selects nothing: the caller says it
/// is not in this record rather than substituting another session for it.
#[cfg(test)]
pub(crate) fn selected_session(facts: &ActivityFacts) -> Option<String> {
    select_session(
        &facts.sessions,
        &facts.txns,
        facts.selected_session.as_deref(),
    )
}

/// The shared Session-selection rule: explicit known Session, working live Session, newest live
/// Session, then newest transaction-only Session. An unknown explicit id selects nothing.
#[cfg(test)]
pub(crate) fn select_session(
    sessions: &[panel::SessionFacts],
    txns: &[panel::TxnFact],
    requested: Option<&str>,
) -> Option<String> {
    if let Some(id) = requested {
        return record_names_session(sessions, txns, id).then(|| id.to_owned());
    }
    if let Some(session) = newest_live_session(sessions, true) {
        return Some(session.id.clone());
    }
    if let Some(session) = newest_live_session(sessions, false) {
        return Some(session.id.clone());
    }
    txns.iter()
        .filter(|txn| txn.session.is_some())
        .max_by(|left, right| {
            left.started_at_ms
                .cmp(&right.started_at_ms)
                .then_with(|| left.id.cmp(&right.id))
        })
        .and_then(|txn| txn.session.clone())
}

/// Whether the record knows a session: a live session's own id, or a ledger group naming it.
#[cfg(test)]
pub(crate) fn record_names_session(
    sessions: &[panel::SessionFacts],
    txns: &[panel::TxnFact],
    id: &str,
) -> bool {
    sessions.iter().any(|session| session.id == id)
        || txns.iter().any(|txn| txn.session.as_deref() == Some(id))
}

/// The live session with the newest `last_call_at_ms`; with `working_only`, one that has an open
/// transaction. A session with no recorded call is the oldest, and the id breaks the tie.
#[cfg(test)]
pub(crate) fn newest_live_session(
    sessions: &[panel::SessionFacts],
    working_only: bool,
) -> Option<&panel::SessionFacts> {
    sessions
        .iter()
        .filter(|session| session.alive)
        .filter(|session| !working_only || session.open_txn.is_some())
        .max_by(|left, right| {
            left.last_call_at_ms
                .unwrap_or(0)
                .cmp(&right.last_call_at_ms.unwrap_or(0))
                .then_with(|| left.id.cmp(&right.id))
        })
}

/// The one plural rule: `1 transaction`, `2 transactions`; `1 row`, `73 rows`.
///
/// `singular` is the whole noun phrase, so an adjective travels with it: `count_noun(1, "failed
/// call")` is `1 failed call`. Every count the page prints goes through this function; the effects
/// line is the one deliberate exception, because it names the label first and the count after it.
#[cfg(test)]
pub(crate) fn count_noun(count: u64, singular: &str) -> String {
    format!("{count} {}", plural_noun(count, singular))
}

/// The noun alone, plural unless the count is one: `call`/`calls`, `row`/`rows`.
///
/// For a count site that already prints its number in its own element — the machine-wide line's
/// `<b data-count-total>`, which the view script rewrites — the noun must not carry a second copy.
#[cfg(test)]
pub(crate) fn plural_noun(count: u64, singular: &str) -> String {
    if count == 1 {
        singular.to_owned()
    } else {
        format!("{singular}s")
    }
}

/// The work one transaction's steps did, as its expanded entry's effects line prints it.
#[derive(Clone, Copy, Debug, Default)]
#[cfg(test)]
pub(crate) struct Effects {
    /// `files.write` calls that ended `ok`: a failed write wrote nothing.
    pub(crate) files_written: usize,
    /// Successful or typed executed-failure `runs.exec` calls, plus allowed calls still running
    /// under the accepted provisional contract.
    pub(crate) processes_run: usize,
    /// Historical ambiguous failures and unclassified outcomes cannot establish execution.
    pub(crate) processes_unknown: usize,
    /// `forward.add` calls that ended `ok`: a forwarding rule was recorded. This does not prove
    /// its listener bound or is reachable. `monitor.add` is never counted here.
    pub(crate) ports: usize,
    /// `browser.open` calls that ended `ok`: one window per successful open.
    pub(crate) windows: usize,
}

/// Count a transaction's effects over its own steps — the rows its expanded entry shows in Did.
///
/// `files.read` is not an effect (a read leaves nothing), and `terminal.*` calls are session I/O,
/// not processes: neither takes a branch. The line prints all four, zero included.
#[cfg(test)]
pub(crate) fn effects(steps: &[LedgerStep]) -> Effects {
    let mut effects = Effects::default();
    for step in steps {
        match step.tool.as_str() {
            "files.write" if step.status == "ok" => effects.files_written += 1,
            "runs.exec" => match step.process {
                ProcessExecution::Ran => effects.processes_run += 1,
                ProcessExecution::Unknown => effects.processes_unknown += 1,
                ProcessExecution::NotRun => {}
            },
            "forward.add" if step.status == "ok" => effects.ports += 1,
            "browser.open" if step.status == "ok" => effects.windows += 1,
            _ => {}
        }
    }
    effects
}

/// The selected session's five numbers, under the goal: its transactions, the receipts' calls,
/// failures and refusals, and the successful writes its own steps show in this window.
#[cfg(test)]
pub(crate) struct SessionTotals {
    pub(crate) transactions: usize,
    pub(crate) calls: u64,
    pub(crate) failures: u64,
    pub(crate) refusals: u64,
    pub(crate) files_written: usize,
}

/// Sum the selected session's groups. Calls, failures and refusals are each retained receipt's own
/// totals; a group without a retained receipt contributes only what this window observed.
#[cfg(test)]
pub(crate) fn session_totals(groups: &[&LedgerGroup]) -> SessionTotals {
    let mut totals = SessionTotals {
        transactions: groups.len(),
        calls: 0,
        failures: 0,
        refusals: 0,
        files_written: 0,
    };
    for group in groups {
        if group.retained {
            totals.calls += group.calls;
            totals.failures += group.failures;
            totals.refusals += group.refusals;
        } else {
            // The plan pins this window fallback as the missing-receipt contract, even though
            // today's orphan groups carry no session and so never reach it.
            totals.calls += group.window_calls as u64;
            totals.failures += group.window_failures as u64;
            totals.refusals += group.window_refusals as u64;
        }
        totals.files_written += effects(&group.steps).files_written;
    }
    totals
}

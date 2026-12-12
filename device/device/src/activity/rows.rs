//! The audit-to-row model of the activity transcript: one transcribed call per row, the
//! actor and group the row carries, the window counts, and the pairing of audit lines
//! into rows.
//!
//! Everything here is a pure function of the bounded audit window plus the caller's
//! clock and boot id; there is no I/O and no host-clock read. The parent module
//! re-exports the public items at `crate::activity`, so their paths are unchanged.

use serde::Serialize;
use serde_json::Value;

use super::TURN_BREAK_MS;
use crate::activity_contract::{
    ActivityActorV1, ActivityProfileAdapter, ActivityRowV1, CanonicalActivityRecordV1,
    ResourceGroup, TimeFormatter,
};
use crate::panel;

/// One transcribed call: the row the server draws and the JSON `/api/activity` streams.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct ActivityRow {
    /// The audit's call id. Two lines of one call share it, and a poll updates a row by it.
    pub(crate) id: u64,
    /// The order of the row's `begin` line: the call's place in the oldest-first transcript. A
    /// cursor names this, so paging cannot skip a call whose `end` lands after a later call began.
    /// It is not the row's index in the window: a window position stops at 200 and shifts as lines
    /// arrive, which would stop the live stream.
    pub(crate) seq: u64,
    /// The order of the row's `end` line, or `None` while the call is running. A poll uses it to
    /// re-deliver the outcome of a call before the cursor and the view uses it to recognise an
    /// update it already has, so a completed row is not churned every second.
    pub(crate) end_seq: Option<u64>,
    /// The `begin` line's epoch milliseconds (the `end`'s when the begin is outside the window).
    pub(crate) at_ms: u64,
    /// `HH:MM:SS` in this machine's timezone.
    pub(crate) time: String,
    /// The exact UTC instant, for the `datetime`/`title` attributes.
    pub(crate) started: String,
    /// From `begin` to `end`, or from `begin` to the read's instant while running.
    pub(crate) duration_ms: u64,
    /// No `end` line is in the window. The page does not invent an outcome for it.
    pub(crate) running: bool,
    /// The tool the `begin` line named, or `unknown` for an orphan `end`.
    pub(crate) tool: String,
    /// The old transcript's one-line description of the tool.
    pub(crate) verb: String,
    /// `runs`, `terminal`, `files` or `other`: the filter's own taxonomy, computed here.
    pub(crate) group: String,
    /// The `begin` line's authorization decision.
    pub(crate) decision: String,
    /// `ok`, `failed` or `running`: the word the audit's facts support.
    pub(crate) status: String,
    /// The `end` line said `ok: false`. A missing end is not a failure.
    pub(crate) failed: bool,
    /// The transport the call arrived through.
    pub(crate) caller: String,
    /// The redacted, capped summary the `begin` line carried.
    pub(crate) args: String,
    /// The `end` line's one-line outcome.
    pub(crate) outcome: String,
    /// The `end` line's closed-set error kind.
    pub(crate) error: String,
    /// The run `runs.exec` produced, when its `end` said so.
    pub(crate) run_id: String,
    /// The terminal session a `terminal.*` call named, when its arguments said so.
    pub(crate) session: String,
    /// True when this row starts a turn: the first row, or one more than [`TURN_BREAK_MS`] after
    /// the previous row.
    pub(crate) turn: bool,
    /// The clock label of this row's turn, so a client adding a row can name the turn it starts
    /// without computing where a turn begins.
    pub(crate) turn_label: String,
    // Ops crosswalk fields (master §4.1/§4.2). Every one is optional and skipped when absent, so a
    // legacy audit line still serializes the byte-identical row existing consumers receive.
    /// Aggregation key minted by the console relay; the device never invents one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) run: Option<String>,
    /// The per-call join key (the code's `trace.call`), shared by a begin and its end.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) call: Option<String>,
    /// The device-scoped unit of work this call rode.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) txn: Option<String>,
    /// Who the audit says called; an id, never a secret.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) actor: Option<ActivityRowActor>,
}

/// Attribution on an ops row: the closed actor kind plus the audit's `token_id` when one proved the
/// caller. The id is not the credential itself, so it is safe to put on the wire.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct ActivityRowActor {
    pub(crate) kind: ActivityActorV1,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) token_id: Option<String>,
}

impl From<ActivityRowV1> for ActivityRow {
    fn from(row: ActivityRowV1) -> Self {
        Self {
            id: row.id,
            seq: row.seq,
            end_seq: row.end_seq,
            at_ms: row.at_ms,
            time: row.time,
            started: row.started,
            duration_ms: row.duration_ms,
            running: row.running,
            tool: row.tool,
            verb: row.verb,
            group: row.group,
            decision: row.decision,
            status: row.status,
            failed: row.failed,
            caller: row.caller,
            args: row.args,
            outcome: row.outcome,
            error: row.error,
            run_id: row.run_id,
            session: row.session,
            turn: row.turn,
            turn_label: row.turn_label,
            run: None,
            call: None,
            txn: None,
            actor: None,
        }
    }
}

/// One answer of `/api/activity`: the rows, the cursor to ask after them, whether the record
/// continues, and the server-computed counts of the whole window so the header never goes stale.
#[derive(Debug, Serialize)]
pub(crate) struct ActivityPage {
    pub(crate) rows: Vec<ActivityRow>,
    /// The greatest begin-`seq` among the rows returned after the caller's cursor; the caller's
    /// `after` when this page added no new begin (an update-only answer does not move it).
    pub(crate) next: u64,
    /// True when more new begins were cut, or (without a cursor) when older rows exist. A page with
    /// a cursor can carry more rows than `limit` when late-end updates accompany the new begins.
    pub(crate) more: bool,
    /// The counts of the whole audit window, not only of the rows on this page.
    pub(crate) counts: GroupCounts,
    /// The boot this window belongs to; not part of the wire answer.
    #[serde(skip)]
    #[cfg(test)]
    pub(crate) boot: u64,
    /// Whether the tail was cut; not part of the wire answer.
    #[serde(skip)]
    #[cfg(test)]
    pub(crate) truncated: bool,
}

/// The counts over the audit window, one field per filter value. The route serializes this as
/// `counts: {total, failed, groups: {runs, terminal, files, other}}`; the view applies the numbers
/// to the header and counts nothing itself.
#[derive(Debug, Default, Serialize)]
pub(crate) struct GroupCounts {
    pub(crate) total: usize,
    pub(crate) failed: usize,
    pub(crate) groups: GroupTally,
}

/// The per-group half of [`GroupCounts`].
#[derive(Debug, Default, Serialize)]
pub(crate) struct GroupTally {
    pub(crate) runs: usize,
    pub(crate) terminal: usize,
    pub(crate) files: usize,
    pub(crate) other: usize,
}

impl GroupCounts {
    pub(super) fn add(&mut self, row: &ActivityRow) {
        self.total += 1;
        if row.failed {
            self.failed += 1;
        }
        match row.group.as_str() {
            "runs" => self.groups.runs += 1,
            "terminal" => self.groups.terminal += 1,
            "files" => self.groups.files += 1,
            _ => self.groups.other += 1,
        }
    }
}

/// The old transcript's one-line description of a tool; an unknown tool has none.
pub(crate) fn tool_verb(tool: &str) -> &'static str {
    match tool {
        "runs.exec" => "run a command",
        "runs.get" => "read a run",
        "runs.list" => "list runs",
        "terminal.open" => "open a terminal",
        "terminal.create" => "open a terminal",
        "terminal.write" => "type into a terminal",
        "terminal.read" => "read a terminal",
        "terminal.close" => "close a terminal",
        "files.read" => "read a file",
        "files.write" => "write a file",
        "files.list" => "list files",
        "screen.capture" => "look at the screen",
        "state.get" => "read machine state",
        "browser.open" => "open a browser",
        "browser.navigate" => "navigate a browser",
        "monitor.add" => "watch an endpoint",
        "monitor.list" => "list watches",
        "monitor.probe" => "probe an endpoint",
        _ => "",
    }
}

/// The transcript's rows from one bounded audit window, oldest first.
///
/// The pairing is the panel's (one `begin` and its `end`), and the order of the row's `begin` line
/// is its `seq`. An `end` the pairing left over is still a fact and becomes an `unknown` row, as the
/// old transcript's addition of a lone `end` did.
pub(crate) fn rows(audit: &[Value], now_ms: u64, boot: u64) -> Vec<ActivityRow> {
    let calls = panel::call_pairs(audit);
    let seqs = line_seqs(audit);
    let mut consumed = vec![false; audit.len()];
    let mut rows = Vec::with_capacity(calls.len());

    for (begin, end) in &calls {
        let Some(begin_index) = line_index(audit, begin) else {
            continue;
        };
        let end_index = end.and_then(|end| line_index(audit, end));
        if let Some(index) = end_index {
            consumed[index] = true;
        }
        let begin_seq = seqs[begin_index];
        let end_seq = end_index.map(|index| seqs[index]);
        if let Some(row) = call_row(begin, *end, begin_seq, end_seq, now_ms, boot) {
            rows.push(row);
        }
    }

    for (index, line) in audit.iter().enumerate() {
        if consumed[index] {
            continue;
        }
        if line.get("event").and_then(Value::as_str) != Some("end") {
            continue;
        }
        if let Some(row) = orphan_row(line, seqs[index], Some(seqs[index]), boot) {
            rows.push(row);
        }
    }

    rows.sort_by_key(|row| row.at_ms);
    assign_turns(&mut rows);

    rows
}

/// How wide one instant's order is: 500 call ids and both halves of each fit under it. The instant
/// is kept in milliseconds and the stride keeps a `seq` under JavaScript's exact-integer range, so
/// the page can round-trip a cursor through JSON without losing it (safe until the year 2255).
pub(super) const SEQ_STRIDE: u64 = 1_000;

/// The order of every audit line: its instant, then its call id, then the half (a `begin` sorts
/// before the `end` that shares its id).
///
/// This is monotonic along the file, so a cursor survives the 200-line window shifting and a call's
/// later `end` always sorts after the `begin` a page has already drawn. A line's position in the
/// window would not: it is at most 200 and moves down as new lines arrive.
fn line_seqs(audit: &[Value]) -> Vec<u64> {
    let mut seqs = Vec::with_capacity(audit.len());
    for line in audit {
        let event = line.get("event").and_then(Value::as_str);
        let id = line.get("id").and_then(Value::as_u64).unwrap_or(0);
        let half = u64::from(event != Some("begin"));
        let local = (id % 500) * 2 + half;
        let at_ms = line.get("ts_ms").and_then(Value::as_u64).unwrap_or(0);
        seqs.push(
            at_ms
                .saturating_mul(SEQ_STRIDE)
                .saturating_add(local)
                .saturating_add(1),
        );
    }

    seqs
}

/// The index of one audit line in the window, by identity: `call_pairs` returned references into it.
fn line_index(audit: &[Value], line: &Value) -> Option<usize> {
    audit
        .iter()
        .position(|candidate| std::ptr::eq(candidate, line))
}

struct ActivityTimeFormatter;

impl TimeFormatter for ActivityTimeFormatter {
    fn time(&self, at_ms: u64) -> Option<String> {
        panel::local_at(at_ms).map(|at| at.format("%H:%M:%S").to_string())
    }

    fn date_time(&self, at_ms: u64) -> Option<String> {
        Some(crate::store::format_utc(at_ms / 1_000))
    }
}

/// Adapt one canonical record without letting an unrepresentable local instant become a blank row.
pub(super) fn activity_row(
    record: &CanonicalActivityRecordV1,
    time: &dyn TimeFormatter,
) -> Option<ActivityRow> {
    time.time(record.event.at_ms)?;
    ActivityProfileAdapter::adapt(record, time)
        .ok()
        .map(ActivityRow::from)
}

fn text_option(line: &Value, key: &str) -> Option<String> {
    line.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// The transcript's exact source facts in the shared canonical shape. Its public identity remains
/// the boot/sequence cursor, and canonical records carry that same real process boot.
pub(super) fn canonical_call_record(
    begin: &Value,
    end: Option<&Value>,
    seq: u64,
    end_seq: Option<u64>,
    now_ms: u64,
    boot: u64,
) -> Option<CanonicalActivityRecordV1> {
    let tool = begin
        .get("tool")
        .and_then(Value::as_str)
        .filter(|tool| !tool.is_empty())?;
    let id = begin.get("id").and_then(Value::as_u64)?;
    let at_ms = begin.get("ts_ms").and_then(Value::as_u64)?;
    let args = text(begin, "args");
    let outcome = end.map(|end| text(end, "outcome")).unwrap_or_default();
    let duration_ms = match end {
        Some(end) => end
            .get("ts_ms")
            .and_then(Value::as_u64)
            .unwrap_or(at_ms)
            .saturating_sub(at_ms),
        None => now_ms.saturating_sub(at_ms),
    };
    let session = crate::activity_contract::activity_session(tool, &args);
    let source_boot = boot.to_string();
    let key = format!("{source_boot}:{id}");

    Some(CanonicalActivityRecordV1 {
        event: crate::activity_contract::ActivityEventV1 {
            key,
            source_boot,
            call_id: Some(id),
            source_seq: seq,
            end_seq,
            at_ms,
            ended_at_ms: end.and_then(|end| end.get("ts_ms").and_then(Value::as_u64)),
            tool: tool.to_owned(),
            group: ResourceGroup::from_tool(tool),
            summary: tool_verb(tool).to_owned(),
            status: crate::activity_contract::call_status(
                begin.get("decision").and_then(Value::as_str),
                end.is_some(),
                end.and_then(|line| line.get("ok").and_then(Value::as_bool)),
            ),
            session: (!session.is_empty()).then_some(session),
            txn: text_option(begin, "txn").or_else(|| end.and_then(|end| text_option(end, "txn"))),
            args_summary: Some(args.clone()),
            outcome_summary: (!outcome.is_empty()).then_some(outcome.clone()),
            actor: None,
        },
        decision: text_option(begin, "decision"),
        transport: text_option(begin, "transport"),
        args,
        outcome,
        error_kind: end.and_then(|end| text_option(end, "error_kind")),
        run_id: end.and_then(|end| text_option(end, "run_id")),
        duration_ms,
        started: crate::store::format_utc(at_ms / 1_000),
    })
}

/// Stamp the ops crosswalk fields onto an adapter-built row, reading only the audit halves.
///
/// Each value is optional: a legacy line that wrote none of them leaves the row byte-identical to
/// the wire shape existing `/activity` and `/api/activity` consumers already parse.
fn stamp_ops_fields(row: &mut ActivityRow, begin: &Value, end: Option<&Value>) {
    let from_halves =
        |key: &str| text_option(begin, key).or_else(|| end.and_then(|end| text_option(end, key)));
    row.run = from_halves("run").filter(|value| !value.is_empty());
    // `call` is the wire alias of `trace.call`. Older lines may carry it either flat or nested.
    row.call = text_option(begin, "call")
        .or_else(|| {
            begin
                .get("trace")
                .and_then(|trace| text_option(trace, "call"))
        })
        .or_else(|| end.and_then(|end| text_option(end, "call")))
        .filter(|value| !value.is_empty());
    row.txn = from_halves("txn").filter(|value| !value.is_empty());
    // An actor is only claimed when a token actually proved one: no identity is guessed from a
    // transport or an argument value, and a legacy line stays byte-identical without this field.
    row.actor = from_halves("token_id")
        .filter(|value| !value.is_empty())
        .map(|token_id| ActivityRowActor {
            kind: ActivityActorV1::Console,
            token_id: Some(token_id),
        });
}

/// One paired call as a row, or `None` when the begin line carries no tool, instant or local time.
fn call_row(
    begin: &Value,
    end: Option<&Value>,
    seq: u64,
    end_seq: Option<u64>,
    now_ms: u64,
    boot: u64,
) -> Option<ActivityRow> {
    let record = canonical_call_record(begin, end, seq, end_seq, now_ms, boot)?;
    let mut row = activity_row(&record, &ActivityTimeFormatter)?;
    stamp_ops_fields(&mut row, begin, end);
    Some(row)
}

/// The `end` the pairing could not attach to a `begin` in the window.
///
/// Its tool is genuinely unknown — the begin line that named it is not here — so the row says
/// `unknown` and groups under `other`. The outcome fields are the end line's own; nothing is inferred.
pub(super) fn canonical_orphan_record(
    line: &Value,
    seq: u64,
    end_seq: Option<u64>,
    boot: u64,
) -> Option<CanonicalActivityRecordV1> {
    let id = line.get("id").and_then(Value::as_u64)?;
    let at_ms = line.get("ts_ms").and_then(Value::as_u64)?;
    let ok = line.get("ok").and_then(Value::as_bool).unwrap_or(false);
    let outcome = text(line, "outcome");
    let source_boot = boot.to_string();
    let key = format!("{source_boot}:{id}");

    Some(CanonicalActivityRecordV1 {
        event: crate::activity_contract::ActivityEventV1 {
            key,
            source_boot,
            call_id: Some(id),
            source_seq: seq,
            end_seq,
            at_ms,
            ended_at_ms: Some(at_ms),
            tool: "unknown".to_owned(),
            group: ResourceGroup::from_tool("unknown"),
            summary: String::new(),
            status: crate::activity_contract::call_status(None, true, Some(ok)),
            session: None,
            txn: text_option(line, "txn"),
            args_summary: None,
            outcome_summary: (!outcome.is_empty()).then_some(outcome.clone()),
            actor: None,
        },
        decision: None,
        transport: text_option(line, "transport"),
        args: String::new(),
        outcome,
        error_kind: text_option(line, "error_kind"),
        run_id: text_option(line, "run_id"),
        duration_ms: 0,
        started: crate::store::format_utc(at_ms / 1_000),
    })
}

fn orphan_row(line: &Value, seq: u64, end_seq: Option<u64>, boot: u64) -> Option<ActivityRow> {
    let record = canonical_orphan_record(line, seq, end_seq, boot)?;
    let mut row = activity_row(&record, &ActivityTimeFormatter)?;
    stamp_ops_fields(&mut row, line, None);
    Some(row)
}

/// One string field of an audit line, or the empty string when it did not write one.
pub(super) fn text(line: &Value, key: &str) -> String {
    line.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

/// Marks the rows that start a turn and gives every row its turn's label.
///
/// The break is the old transcript's: a call more than eight seconds after the turn's first call
/// opens the next turn. The first row always opens one.
fn assign_turns(rows: &mut [ActivityRow]) {
    let mut turn_start: Option<u64> = None;
    let mut label = String::new();
    for row in rows {
        let starts = match turn_start {
            None => true,
            Some(start) => row.at_ms.saturating_sub(start) > TURN_BREAK_MS,
        };
        if starts {
            turn_start = Some(row.at_ms);
            label = row.time.clone();
            row.turn = true;
        }
        row.turn_label = label.clone();
    }
}

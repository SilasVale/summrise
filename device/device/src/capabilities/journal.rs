//! `journal`: the declaration's implementation. The bus is `summrise_bus`; this module is the tool
//! surface and the document shapes its answers have.

use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

use crate::mcp::ToolError;
use summrise_core::capabilities::journal::CAPABILITY;

mod parse;
#[allow(unused_imports)] // call() names these through the parent
use self::parse::{parse_day_range, parse_read_window, parse_traces};

/// The longest a trace id may be.
const MAX_TRACE_CHARS: usize = 128;

const DAY_LOOKBACK_ROWS: usize = 2_000;

const DAY_LOOKBACK_PAGE: usize = 200;

/// The call a journal row belongs to, when its trace names one.
fn call_of(envelope: &summrise_bus::Envelope) -> Option<&str> {
    envelope
        .trace
        .as_ref()
        .and_then(|trace| trace.get("call"))
        .and_then(Value::as_str)
}

/// Whether `tool` is one this capability declares.
pub fn owns(tool: &str) -> bool {
    CAPABILITY
        .tools
        .iter()
        .any(|declared| declared.name == tool)
}

/// Every tool this capability declares, for the registry-alignment test.
#[cfg(test)]
pub fn names() -> impl Iterator<Item = &'static str> {
    CAPABILITY.tools.iter().map(|tool| tool.name)
}

/// Run one of this capability's tools against the bus, when this process has one.
pub fn call(
    tool: &str,
    arguments: Map<String, Value>,
    bus: Option<&summrise_bus::Bus>,
) -> Result<String, ToolError> {
    match tool {
        "journal.read" => {
            let (before_seq, limit) = parse_read_window(arguments, tool)?;
            let Some(bus) = bus else {
                return Ok(no_journal_window_document().to_string());
            };
            let (window, bus_more) = bus.read_window(before_seq, limit + 1).map_err(|error| {
                ToolError::Refused(format!("{tool}: the journal could not be read: {error}"))
            })?;
            let shown = window.len().min(limit);
            let more = bus_more || window.len() > limit;
            Ok(journal_rows_document(bus, &window, shown, more).to_string())
        }
        "journal.get" => {
            let traces = parse_traces(arguments, tool)?;
            let Some(bus) = bus else {
                return Ok(no_journal_document().to_string());
            };
            let rows = bus.scan_newest(SCAN_ROWS).map_err(|error| {
                ToolError::Refused(format!("{tool}: the journal could not be read: {error}"))
            })?;
            Ok(journal_traces_document(bus, &traces, &rows).to_string())
        }
        "journal.day" => {
            let (day_start, day_end) = parse_day_range(arguments, tool)?;
            let Some(bus) = bus else {
                return Ok(no_journal_day_document(day_start, day_end).to_string());
            };
            let (rows, more) =
                bus.read_between(day_start, day_end, MAX_DAY_ROWS)
                    .map_err(|error| {
                        ToolError::Refused(format!(
                            "{tool}: the journal could not be read: {error}"
                        ))
                    })?;
            Ok(day_calls_document(bus, day_start, day_end, &rows, more).to_string())
        }
        other => Err(ToolError::Internal(format!(
            "{other}: the journal capability does not declare this tool"
        ))),
    }
}

const SCAN_ROWS: usize = 10_000;

const MAX_READ_ROWS: usize = 200;

const MAX_DAY_ROWS: usize = 20_000;

const MAX_DAY_SPAN_MS: u64 = 26 * 60 * 60 * 1000;

const MAX_TRACES: usize = 512;

fn no_journal_document() -> Value {
    json!({
        "journal": false,
        "oldest_seq": 0,
        "last_seq": 0,
        "scanned": 0,
        "bounded": false,
        "traces": [],
        "missing": [],
    })
}

fn no_journal_day_document(day_start: u64, day_end: u64) -> Value {
    json!({
        "journal": false,
        "day_start_ms": day_start,
        "day_end_ms": day_end,
        "oldest_seq": 0,
        "last_seq": 0,
        "scanned": 0,
        "more": false,
        "calls": {
            "console": { "calls": 0, "failed": 0 },
            "panel": { "calls": 0, "failed": 0 },
            "mesh": { "calls": 0, "failed": 0 },
            "loopback": { "calls": 0, "failed": 0 },
            "unknown": { "calls": 0, "failed": 0 },
        },
    })
}

/// The single failure rule for a day row: only an explicit boolean `true` on the `ok` the device
/// published is a successful call. Everything else — false, absent, null, a non-boolean — is a
/// failed call. This reads the one verdict T2 publishes; it never derives a second one.
fn row_failed(payload: &Value) -> bool {
    payload.get("ok").and_then(Value::as_bool) != Some(true)
}

fn day_calls_document(
    bus: &summrise_bus::Bus,
    day_start: u64,
    day_end: u64,
    rows: &[summrise_bus::Envelope],
    more: bool,
) -> Value {
    let mut doors: HashMap<String, String> = HashMap::new();
    let mut unresolved: HashSet<String> = HashSet::new();
    for row in rows {
        let Some(call) = call_of(row) else { continue };
        match row.kind.as_str() {
            "call.started" => {
                if let Some(door) = row.payload.get("door").and_then(Value::as_str) {
                    doors.insert(call.to_owned(), door.to_owned());
                }
            }
            "call.finished" | "call.denied" if !doors.contains_key(call) => {
                unresolved.insert(call.to_owned());
            }
            _ => {}
        }
    }

    // **THE HALF BELOW THE DAY, BOUNDED.** A call that started before midnight and finished after it
    // is an outcome of the day whose door is on the older row. Reading just below the oldest row of
    // the range resolves those halves; a call starting further back is unknown by the rule, not by
    // silence.
    let mut cursor = rows.last().map(|row| row.seq);
    let mut looked = 0;
    while !unresolved.is_empty() && looked < DAY_LOOKBACK_ROWS {
        let Some(before) = cursor else { break };
        let Ok((window, _)) = bus.read_window(Some(before), DAY_LOOKBACK_PAGE) else {
            break;
        };
        if window.is_empty() {
            break;
        }
        for row in &window {
            if row.kind != "call.started" {
                continue;
            }
            let Some(call) = call_of(row) else { continue };
            if !unresolved.contains(call) {
                continue;
            }
            if let Some(door) = row.payload.get("door").and_then(Value::as_str) {
                doors.insert(call.to_owned(), door.to_owned());
                unresolved.remove(call);
            }
        }
        looked += window.len();
        cursor = window.last().map(|row| row.seq);
    }

    let mut counts: BTreeMap<&'static str, (u64, u64)> = BTreeMap::from([
        ("console", (0, 0)),
        ("panel", (0, 0)),
        ("mesh", (0, 0)),
        ("loopback", (0, 0)),
        ("unknown", (0, 0)),
    ]);
    for row in rows {
        if !matches!(row.kind.as_str(), "call.finished" | "call.denied") {
            continue;
        }
        let door = call_of(row)
            .and_then(|call| doors.get(call))
            .map(String::as_str)
            .filter(|door| matches!(*door, "console" | "panel" | "mesh" | "loopback"))
            .unwrap_or("unknown");
        let failed = row_failed(&row.payload);
        let entry = counts
            .get_mut(door)
            .expect("the five doors are initialized");
        entry.0 += 1;
        if failed {
            entry.1 += 1;
        }
    }

    let oldest_seq = bus.oldest_seq();
    let oldest_ts = if oldest_seq == 0 {
        None
    } else {
        bus.read_window(Some(oldest_seq.saturating_add(1)), 1)
            .ok()
            .and_then(|(window, _)| window.into_iter().next())
            .map(|row| row.ts)
    };

    let mut document = json!({
        "journal": true,
        "day_start_ms": day_start,
        "day_end_ms": day_end,
        "oldest_seq": oldest_seq,
        "last_seq": bus.last_seq(),
        "scanned": rows.len(),
        "more": more,
        "calls": counts
            .into_iter()
            .map(|(door, (calls, failed))| {
                (door.to_owned(), json!({ "calls": calls, "failed": failed }))
            })
            .collect::<serde_json::Map<_, _>>(),
    });
    if let Some(ts) = oldest_ts {
        document["oldest_ts"] = json!(ts);
    }
    document
}

fn no_journal_window_document() -> Value {
    json!({
        "journal": false,
        "oldest_seq": 0,
        "last_seq": 0,
        "rows": [],
        "more": false,
    })
}

fn machine_row(envelope: &summrise_bus::Envelope) -> Value {
    let payload = &envelope.payload;
    let mut row = json!({
        "seq": envelope.seq,
        "ts": envelope.ts,
        "type": envelope.kind,
        "payload_bytes": serde_json::to_string(payload)
            .map(|text| text.len() as u64)
            .unwrap_or(0),
    });
    if let Some(trace) = envelope
        .trace
        .as_ref()
        .and_then(|trace| trace.get("call"))
        .and_then(Value::as_str)
    {
        row["trace"] = json!(trace);
    }
    // A tool name and an outcome belong to a call. The envelope's `type` is what says so, so the
    // rule is the row's own rather than a payload field a caller could invent.
    if envelope.kind.starts_with("call.") {
        if let Some(tool) = payload.get("tool").and_then(Value::as_str) {
            row["tool"] = json!(tool);
        }
        if let Some(ok) = payload.get("ok").and_then(Value::as_bool) {
            row["ok"] = json!(ok);
        }
        if let Some(reason) = payload.get("reason").and_then(Value::as_str) {
            row["reason"] = json!(reason);
        }
        if let Some(door) = payload.get("door").and_then(Value::as_str) {
            row["door"] = json!(door);
        }
        // The verdict fields the audit and the bus already agree on, each a named scalar from the
        // allow-list. There is no generic payload relay: a secret, path, command, argument or output
        // body on the row stays off the projection, and no field is invented here.
        if let Some(error_kind) = payload.get("error_kind").and_then(Value::as_str) {
            row["error_kind"] = json!(error_kind);
        }
        if let Some(outcome) = payload.get("outcome").and_then(Value::as_str) {
            row["outcome"] = json!(outcome);
        }
        if let Some(run_id) = payload.get("run_id").and_then(Value::as_str) {
            row["run_id"] = json!(run_id);
        }
    }
    row
}

fn journal_rows_document(
    bus: &summrise_bus::Bus,
    window: &[summrise_bus::Envelope],
    shown: usize,
    more: bool,
) -> Value {
    // **THE DOOR IS WRITTEN ON THE HALF THAT HAS IT.** A call's arrival is on `call.started`; its
    // outcome half carries only the tool and whether it worked. A page drawing outcomes would have to
    // read both halves to say who called, so the window carries the door across, by the `trace.call`
    // the two halves already share. Reading one row past the page is what keeps a door from
    // disappearing just because its outcome sat on the boundary; a started half truly outside the
    // window still leaves the door unknown, rather than a guess.
    let doors: std::collections::HashMap<&str, &str> = window
        .iter()
        .filter(|row| row.kind == "call.started")
        .filter_map(|row| {
            let call = row.trace.as_ref()?.get("call")?.as_str()?;
            Some((call, row.payload.get("door")?.as_str()?))
        })
        .collect();
    let summarised: Vec<Value> = window
        .iter()
        .take(shown)
        .map(|row| {
            let mut summarised = machine_row(row);
            if summarised.get("door").is_none() {
                if let Some(door) = summarised
                    .get("trace")
                    .and_then(Value::as_str)
                    .and_then(|call| doors.get(call))
                {
                    summarised["door"] = json!(door);
                }
            }
            summarised
        })
        .collect();
    json!({
        "journal": true,
        "oldest_seq": bus.oldest_seq(),
        "last_seq": bus.last_seq(),
        "rows": summarised,
        "more": more,
    })
}

fn trace_matches(rows: &[summrise_bus::Envelope], traces: &[String]) -> (Vec<String>, Vec<String>) {
    let held: std::collections::HashSet<&str> = rows
        .iter()
        .filter_map(|row| row.trace.as_ref())
        .filter_map(|trace| trace.get("call"))
        .filter_map(Value::as_str)
        .collect();
    let mut found = Vec::new();
    let mut missing = Vec::new();
    for trace in traces {
        if held.contains(trace.as_str()) {
            found.push(trace.clone());
        } else {
            missing.push(trace.clone());
        }
    }
    (found, missing)
}

fn journal_traces_document(
    bus: &summrise_bus::Bus,
    traces: &[String],
    rows: &[summrise_bus::Envelope],
) -> Value {
    let (found, missing) = trace_matches(rows, traces);
    let bounded = rows.len() >= SCAN_ROWS;
    json!({
        "journal": true,
        "oldest_seq": bus.oldest_seq(),
        "last_seq": bus.last_seq(),
        "scanned": rows.len(),
        "bounded": bounded,
        "traces": found,
        "missing": if bounded { Vec::new() } else { missing },
    })
}

#[cfg(test)]
mod tests {
    use super::row_failed;
    use serde_json::json;

    /// `journal.day` follows the one `ok` the device publishes. Nothing less than a real boolean
    /// `true` is a success: an absent `ok`, a null, or a string that merely looks like one is a
    /// failed call, never a silent success.
    #[test]
    fn a_row_without_ok_counts_as_failed() {
        assert!(!row_failed(&json!({"ok": true})));
        assert!(row_failed(&json!({"ok": false})));
        assert!(row_failed(&json!({})), "a missing ok is not a success");
        assert!(
            row_failed(&json!({"ok": "true"})),
            "a non-bool ok is not a success"
        );
        assert!(
            row_failed(&json!({"ok": null})),
            "a null ok is not a success"
        );
    }
}

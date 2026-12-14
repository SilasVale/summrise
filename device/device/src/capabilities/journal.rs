//! `journal`: the declaration's implementation. The bus is `summrise_bus`; this module is the tool
//! surface and the document shapes its answers have.

use serde_json::{Map, Value};

use crate::mcp::ToolError;
use summrise_core::capabilities::journal::CAPABILITY;

mod documents;
#[allow(unused_imports)] // call() names these through the parent
use self::documents::{
    day_calls_document, journal_rows_document, journal_traces_document, no_journal_day_document,
    no_journal_document, no_journal_window_document,
};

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

#[cfg(test)]
mod tests {
    use super::documents::row_failed;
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

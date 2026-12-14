//! The tool surface: what this capability owns, its declaration, and the one
//! dispatcher that runs a tool against the bus, with the bounds it reads by.
//!
//! Split from `journal.rs` by cluster.

use serde_json::{Map, Value};

use summrise_core::capabilities::journal::CAPABILITY;

use crate::mcp::ToolError;

use super::documents::{
    day_calls_document, journal_rows_document, journal_traces_document, no_journal_day_document,
    no_journal_document, no_journal_window_document,
};
use super::parse::{parse_day_range, parse_read_window, parse_traces};

/// The longest a trace id may be.
pub(super) const MAX_TRACE_CHARS: usize = 128;

pub(super) const DAY_LOOKBACK_ROWS: usize = 2_000;

pub(super) const DAY_LOOKBACK_PAGE: usize = 200;

/// The call a journal row belongs to, when its trace names one.
pub(super) fn call_of(envelope: &summrise_bus::Envelope) -> Option<&str> {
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

pub(super) const SCAN_ROWS: usize = 10_000;

pub(super) const MAX_READ_ROWS: usize = 200;

pub(super) const MAX_DAY_ROWS: usize = 20_000;

pub(super) const MAX_DAY_SPAN_MS: u64 = 26 * 60 * 60 * 1000;

pub(super) const MAX_TRACES: usize = 512;

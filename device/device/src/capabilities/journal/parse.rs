//! Argument parsing for the journal tools: the trace list, the day range and
//! the read window, each refused with the tool's own sentence.
//!
//! Split from `journal.rs` by cluster.

use serde_json::{Map, Value};

use crate::mcp::ToolError;

use super::dispatch::{MAX_DAY_SPAN_MS, MAX_READ_ROWS, MAX_TRACES, MAX_TRACE_CHARS};

pub(super) fn parse_traces(
    arguments: Map<String, Value>,
    tool: &str,
) -> Result<Vec<String>, ToolError> {
    let invalid = |rule: String| ToolError::Arguments(format!("{tool}: {rule}"));
    if let Some(unknown) = arguments.keys().find(|key| key.as_str() != "traces") {
        return Err(invalid(format!(
            "the argument `{unknown}` is not what this tool takes; it takes `traces`"
        )));
    }
    let Some(value) = arguments.get("traces") else {
        return Err(invalid(
            "the argument `traces` is required: it names the call traces to look for".to_owned(),
        ));
    };
    let Some(items) = value.as_array() else {
        return Err(invalid(
            "`traces` is an array of trace ids, the value of a call's `trace.call`".to_owned(),
        ));
    };
    if items.is_empty() {
        return Err(invalid(
            "`traces` names at least one trace, and this call named none".to_owned(),
        ));
    }
    if items.len() > MAX_TRACES {
        return Err(invalid(format!(
            "`traces` names at most {MAX_TRACES} traces, and this call named {}",
            items.len()
        )));
    }
    let mut traces = Vec::with_capacity(items.len());
    for (position, item) in items.iter().enumerate() {
        let Some(trace) = item.as_str() else {
            return Err(invalid(format!(
                "`traces[{position}]` is a string, the value of a call's `trace.call`"
            )));
        };
        if trace.is_empty() {
            return Err(invalid(format!(
                "`traces[{position}]` is not empty: a trace names a call"
            )));
        }
        if trace.chars().count() > MAX_TRACE_CHARS {
            return Err(invalid(format!(
                "`traces[{position}]` is at most {MAX_TRACE_CHARS} characters"
            )));
        }
        traces.push(trace.to_owned());
    }
    Ok(traces)
}
pub(super) fn parse_day_range(
    arguments: Map<String, Value>,
    tool: &str,
) -> Result<(u64, u64), ToolError> {
    let invalid = |rule: String| ToolError::Arguments(format!("{tool}: {rule}"));
    if arguments
        .keys()
        .any(|key| !matches!(key.as_str(), "day_start_ms" | "day_end_ms"))
    {
        return Err(invalid(
            "the arguments are not what this tool takes; it takes `day_start_ms` and `day_end_ms`"
                .to_owned(),
        ));
    }
    let start = match arguments.get("day_start_ms").and_then(Value::as_u64) {
        Some(start) => start,
        None => {
            return Err(invalid(
                "`day_start_ms` is the range's first moment, in Unix milliseconds".to_owned(),
            ))
        }
    };
    let end = match arguments.get("day_end_ms").and_then(Value::as_u64) {
        Some(end) => end,
        None => {
            return Err(invalid(
                "`day_end_ms` is the moment after the range, in Unix milliseconds".to_owned(),
            ))
        }
    };
    if end <= start {
        return Err(invalid(
            "`day_end_ms` must be after `day_start_ms`: the range is half-open, [start, end)"
                .to_owned(),
        ));
    }
    if end - start > MAX_DAY_SPAN_MS {
        return Err(invalid(format!(
            "the range must be no more than {} hours apart",
            MAX_DAY_SPAN_MS / 3_600_000
        )));
    }
    Ok((start, end))
}
pub(super) fn parse_read_window(
    arguments: Map<String, Value>,
    tool: &str,
) -> Result<(Option<u64>, usize), ToolError> {
    let invalid = |rule: String| ToolError::Arguments(format!("{tool}: {rule}"));
    if arguments
        .keys()
        .any(|key| !matches!(key.as_str(), "before_seq" | "limit"))
    {
        // **THE RULE, NOT THE VALUE.** An unknown key is a caller's own bytes; naming it back would
        // echo whatever was sent, which is the rule this tool's refusals keep (a client that put a
        // secret in the wrong field must not read it out of the refusal). The two keys it does take
        // are the rule, so they are the sentence.
        return Err(invalid(
            "the arguments are not what this tool takes; it takes `limit` and `before_seq`"
                .to_owned(),
        ));
    }
    let Some(value) = arguments.get("limit") else {
        return Err(invalid(
            "the argument `limit` is required: it says how many rows to answer".to_owned(),
        ));
    };
    let Some(count) = value.as_u64() else {
        return Err(invalid(
            "`limit` is a whole number of rows, at least one".to_owned(),
        ));
    };
    if count == 0 || count > MAX_READ_ROWS as u64 {
        // The number asked for is the caller's, never the machine's: the refusal states the bound,
        // not the value that crossed it.
        return Err(invalid(format!(
            "`limit` is between 1 and {MAX_READ_ROWS} rows"
        )));
    }
    let before_seq =
        match arguments.get("before_seq") {
            None => None,
            Some(value) => match value.as_u64() {
                Some(seq) if seq >= 1 => Some(seq),
                _ => return Err(invalid(
                    "`before_seq` is the last sequence the caller drew, a whole number at least 1"
                        .to_owned(),
                )),
            },
        };
    Ok((before_seq, count as usize))
}

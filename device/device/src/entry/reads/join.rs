//! `GET /audit/join?device=&traces=` at the hub entry (S4b T3): which of these calls the machine's
//! journal still holds, read through the internal unary `journal.get` route.
//!
//! One target read, one ingress row (`audit.join`) for a remote attempt, zero rows for the hub's
//! own device. The target's six facts relay unchanged; a target that answered but could not answer
//! this question leaves `unknown: true` with a closed `reason`, never a fabricated empty join.

use axum::http::Uri;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use summrise_control::ApiError;

use super::forward::{self, ReadOutcome};
use super::{parse_query, resolve, ReadState};
use crate::entry::door::DoorState;
use crate::entry::routes::RouteId;

/// One join may ask about at most this many traces (the capability's bound, stated first).
const MAX_JOIN_TRACES: usize = 128;

/// One trace is at most this many characters (the capability's bound, stated first).
const MAX_JOIN_TRACE_CHARS: usize = 128;

/// `?device=&traces=` — `traces` is one comma-separated string, order kept, duplicates kept.
#[derive(Deserialize)]
struct JoinQuery {
    device: Option<String>,
    traces: Option<String>,
}

/// One join as `/audit/join` serves it: the console's fixed wire contract.
#[derive(serde::Serialize)]
struct JoinView {
    device: String,
    asked: usize,
    joined: Vec<String>,
    missing: Vec<String>,
    unknown: bool,
    journal: bool,
    bounded: bool,
    oldest_seq: u64,
    last_seq: u64,
    read_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
}

/// The device's own facts about a join, already relayed unchanged.
struct JoinFacts {
    joined: Vec<String>,
    missing: Vec<String>,
    journal: bool,
    bounded: bool,
    oldest_seq: u64,
    last_seq: u64,
}

/// `GET /audit/join?device=&traces=`: which of these calls the machine's journal still holds.
pub(crate) async fn audit_join(
    state: &DoorState,
    reads: &ReadState,
    route: RouteId,
    uri: &Uri,
    now_ms: u64,
) -> Response {
    let query: JoinQuery = match parse_query(uri) {
        Ok(query) => query,
        Err(error) => return error.into_response(),
    };
    let target = match resolve::required_device(reads, query.device.as_deref()) {
        Ok(target) => target,
        Err(response) => return response,
    };
    let traces = match join_traces(query.traces.as_deref().unwrap_or_default()) {
        Ok(traces) => traces,
        Err(error) => return error.into_response(),
    };
    let asked = traces.len();
    let mut arguments = Map::new();
    arguments.insert("traces".to_owned(), json!(traces));
    let device = target.wire_id.clone();
    forward::serve_read(
        state,
        reads,
        route,
        &target,
        "journal.get",
        arguments,
        now_ms,
        move |outcome| {
            let mut view = JoinView {
                device,
                asked,
                joined: Vec::new(),
                missing: Vec::new(),
                unknown: false,
                journal: false,
                bounded: false,
                oldest_seq: 0,
                last_seq: 0,
                read_at_ms: now_ms,
                reason: None,
            };
            match outcome {
                ReadOutcome::Doc(document) => match join_facts(&document) {
                    Some(facts) => {
                        view.joined = facts.joined;
                        view.missing = facts.missing;
                        view.journal = facts.journal;
                        view.bounded = facts.bounded;
                        view.oldest_seq = facts.oldest_seq;
                        view.last_seq = facts.last_seq;
                    }
                    None => {
                        view.unknown = true;
                        view.reason = Some("malformed");
                    }
                },
                ReadOutcome::Unanswered(reason) => {
                    view.unknown = true;
                    view.reason = Some(reason);
                }
            }
            Json(view).into_response()
        },
    )
    .await
}

/// Parse the comma-separated trace list, or the 400 that names the rule it broke.
fn join_traces(text: &str) -> Result<Vec<String>, ApiError> {
    let traces: Vec<&str> = text.split(',').map(str::trim).collect();
    if traces.len() > MAX_JOIN_TRACES {
        return Err(ApiError::bad_request("invalid_traces").saying(format!(
            "one join may ask about at most {MAX_JOIN_TRACES} traces; ask about a shorter window"
        )));
    }
    if let Some(long) = traces
        .iter()
        .find(|trace| trace.chars().count() > MAX_JOIN_TRACE_CHARS)
    {
        return Err(ApiError::bad_request("invalid_traces").saying(format!(
            "each trace is at most {MAX_JOIN_TRACE_CHARS} characters, and one of these is {}",
            long.chars().count()
        )));
    }
    if traces.iter().all(|trace| trace.is_empty()) {
        return Err(ApiError::bad_request("invalid_traces").saying(
            "name at least one trace to join; ?traces= is a comma-separated list of the calls the \
             window drew",
        ));
    }
    if traces.iter().any(|trace| trace.is_empty()) {
        return Err(ApiError::bad_request("invalid_traces")
            .saying("every trace must be a non-empty string, and this list has an empty entry"));
    }
    Ok(traces.into_iter().map(str::to_owned).collect())
}

/// The join facts inside the target's document, each field required.
fn join_facts(body: &Value) -> Option<JoinFacts> {
    Some(JoinFacts {
        joined: string_array(body.get("traces")?)?,
        missing: string_array(body.get("missing")?)?,
        journal: body.get("journal")?.as_bool()?,
        bounded: body.get("bounded")?.as_bool()?,
        oldest_seq: body.get("oldest_seq")?.as_u64()?,
        last_seq: body.get("last_seq")?.as_u64()?,
    })
}

/// A JSON array of strings as a `Vec<String>`, or `None` when one entry is not a string.
fn string_array(value: &Value) -> Option<Vec<String>> {
    value
        .as_array()?
        .iter()
        .map(|entry| entry.as_str().map(str::to_owned))
        .collect()
}

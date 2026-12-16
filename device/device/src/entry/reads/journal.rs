//! `GET /journal/read` and `GET /journal/day` at the hub entry (S4b T3).
//!
//! Each is one target read through the internal unary mesh route (`journal.read`/`journal.day`)
//! with the console's exact query refusals, limits and wire views. The hub's own device is served
//! in-process (zero rows/pair); a remote target is one dial and one ingress row. The answer relays
//! the target's facts field by field; a target that answered something other than the view leaves
//! the view `unknown: true` with a closed `reason`, never an empty window that reads as "the
//! machine recorded nothing".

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

/// The most rows one journal read answers (the capability's own bound, stated first).
const MAX_JOURNAL_ROWS: usize = 200;

/// The widest day count range: 26 hours, the capability's own bound (a DST day plus margin).
const MAX_DAY_SPAN_MS: u64 = 26 * 3_600_000;

/// The `?device=&before=&limit=` shape `/journal/read` reads.
#[derive(Deserialize)]
struct JournalReadQuery {
    device: Option<String>,
    before: Option<String>,
    limit: Option<String>,
}

/// The `?device=&from=&to=` shape `/journal/day` reads.
#[derive(Deserialize)]
struct JournalDayQuery {
    device: Option<String>,
    from: Option<String>,
    to: Option<String>,
}

/// One window as `/journal/read` serves it: the console's fixed wire contract.
#[derive(serde::Serialize)]
struct JournalReadView {
    device: String,
    journal: bool,
    oldest_seq: u64,
    last_seq: u64,
    rows: Vec<MachineRow>,
    more: bool,
    read_at_ms: u64,
    unknown: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
}

/// One row of the machine's record, as the page draws it: a summary, never a payload.
#[derive(serde::Serialize)]
struct MachineRow {
    seq: u64,
    #[serde(rename = "type")]
    kind: String,
    ts: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    trace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ok: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    door: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    payload_bytes: Option<u64>,
}

/// The device's own window, already relayed field by field.
struct JournalFacts {
    journal: bool,
    oldest_seq: u64,
    last_seq: u64,
    rows: Vec<MachineRow>,
    more: bool,
}

/// One day as `/journal/day` serves it: the console's fixed wire contract.
#[derive(serde::Serialize)]
struct JournalDayView {
    device: String,
    journal: bool,
    day_start_ms: u64,
    day_end_ms: u64,
    oldest_seq: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    oldest_ts: Option<String>,
    last_seq: u64,
    scanned: u64,
    more: bool,
    calls: DayCalls,
    read_at_ms: u64,
    unknown: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
}

/// One door's count inside a day: the calls that finished and how many failed.
#[derive(serde::Serialize, Clone, Copy)]
struct DayCallCount {
    calls: u64,
    failed: u64,
}

/// The five doors a journal row can name.
#[derive(serde::Serialize)]
struct DayCalls {
    console: DayCallCount,
    panel: DayCallCount,
    mesh: DayCallCount,
    loopback: DayCallCount,
    unknown: DayCallCount,
}

impl DayCalls {
    /// The all-zero day a view starts from before the target's facts arrive.
    fn zero() -> Self {
        let zero = DayCallCount {
            calls: 0,
            failed: 0,
        };
        Self {
            console: zero,
            panel: zero,
            mesh: zero,
            loopback: zero,
            unknown: zero,
        }
    }
}

/// The device's own day, already relayed field by field.
struct JournalDayFacts {
    journal: bool,
    day_start_ms: u64,
    day_end_ms: u64,
    oldest_seq: u64,
    oldest_ts: Option<String>,
    last_seq: u64,
    scanned: u64,
    more: bool,
    calls: DayCalls,
}

/// `GET /journal/read?device=&before=&limit=`: the window the machine's own journal holds.
pub(crate) async fn read(
    state: &DoorState,
    reads: &ReadState,
    route: RouteId,
    uri: &Uri,
    now_ms: u64,
) -> Response {
    let query: JournalReadQuery = match parse_query(uri) {
        Ok(query) => query,
        Err(error) => return error.into_response(),
    };
    let target = match resolve::required_device(reads, query.device.as_deref()) {
        Ok(target) => target,
        Err(response) => return response,
    };
    let limit = match journal_limit(query.limit.as_deref()) {
        Ok(limit) => limit,
        Err(error) => return error.into_response(),
    };
    let before = match journal_before(query.before.as_deref()) {
        Ok(before) => before,
        Err(error) => return error.into_response(),
    };
    let mut arguments = Map::new();
    arguments.insert("limit".to_owned(), json!(limit));
    if let Some(before) = before {
        arguments.insert("before_seq".to_owned(), json!(before));
    }
    let device = target.wire_id.clone();
    forward::serve_read(
        state,
        reads,
        route,
        &target,
        "journal.read",
        arguments,
        now_ms,
        move |outcome| {
            let mut view = JournalReadView {
                device,
                journal: false,
                oldest_seq: 0,
                last_seq: 0,
                rows: Vec::new(),
                more: false,
                read_at_ms: now_ms,
                unknown: false,
                reason: None,
            };
            match outcome {
                ReadOutcome::Doc(document) => match journal_facts(&document) {
                    Some(facts) => {
                        view.journal = facts.journal;
                        view.oldest_seq = facts.oldest_seq;
                        view.last_seq = facts.last_seq;
                        view.rows = facts.rows;
                        view.more = facts.more;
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

/// `GET /journal/day?device=&from=&to=`: the machine's own count of a day.
pub(crate) async fn day(
    state: &DoorState,
    reads: &ReadState,
    route: RouteId,
    uri: &Uri,
    now_ms: u64,
) -> Response {
    let query: JournalDayQuery = match parse_query(uri) {
        Ok(query) => query,
        Err(error) => return error.into_response(),
    };
    let target = match resolve::required_device(reads, query.device.as_deref()) {
        Ok(target) => target,
        Err(response) => return response,
    };
    let from = match journal_day_moment(
        query.from.as_deref(),
        "from",
        "invalid_day_from",
        "?from= is the day's first moment, in Unix milliseconds",
    ) {
        Ok(from) => from,
        Err(error) => return error.into_response(),
    };
    let to = match journal_day_moment(
        query.to.as_deref(),
        "to",
        "invalid_day_to",
        "?to= is the moment after the day, in Unix milliseconds",
    ) {
        Ok(to) => to,
        Err(error) => return error.into_response(),
    };
    if to <= from {
        return ApiError::bad_request("invalid_day_range")
            .saying("to must be after from: the range is half-open, [from, to)")
            .into_response();
    }
    if to - from > MAX_DAY_SPAN_MS {
        return ApiError::bad_request("invalid_day_span")
            .saying(format!(
                "the range must be no more than {} hours apart",
                MAX_DAY_SPAN_MS / 3_600_000
            ))
            .into_response();
    }
    let mut arguments = Map::new();
    arguments.insert("day_start_ms".to_owned(), json!(from));
    arguments.insert("day_end_ms".to_owned(), json!(to));
    let device = target.wire_id.clone();
    forward::serve_read(
        state,
        reads,
        route,
        &target,
        "journal.day",
        arguments,
        now_ms,
        move |outcome| {
            let mut view = JournalDayView {
                device,
                journal: false,
                day_start_ms: from,
                day_end_ms: to,
                oldest_seq: 0,
                oldest_ts: None,
                last_seq: 0,
                scanned: 0,
                more: false,
                calls: DayCalls::zero(),
                read_at_ms: now_ms,
                unknown: false,
                reason: None,
            };
            match outcome {
                ReadOutcome::Doc(document) => match journal_day_facts(&document) {
                    Some(facts) => {
                        view.journal = facts.journal;
                        view.day_start_ms = facts.day_start_ms;
                        view.day_end_ms = facts.day_end_ms;
                        view.oldest_seq = facts.oldest_seq;
                        view.oldest_ts = facts.oldest_ts;
                        view.last_seq = facts.last_seq;
                        view.scanned = facts.scanned;
                        view.more = facts.more;
                        view.calls = facts.calls;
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

/// Parse `?limit=`: a whole number from 1 to [`MAX_JOURNAL_ROWS`], defaulting to the full page.
fn journal_limit(text: Option<&str>) -> Result<usize, ApiError> {
    let Some(text) = text else {
        return Ok(MAX_JOURNAL_ROWS);
    };
    let invalid = || {
        ApiError::bad_request("invalid_limit").saying(format!(
            "limit must be a whole number from 1 to {MAX_JOURNAL_ROWS}; ?limit= is how many rows of \
             the machine's journal to read"
        ))
    };
    match text.parse::<usize>() {
        Ok(limit) if (1..=MAX_JOURNAL_ROWS).contains(&limit) => Ok(limit),
        _ => Err(invalid()),
    }
}

/// Parse `?before=`: the sequence of the last row the page already drew, or `None` for newest.
fn journal_before(text: Option<&str>) -> Result<Option<u64>, ApiError> {
    let Some(text) = text else {
        return Ok(None);
    };
    match text.parse::<u64>() {
        Ok(before) if before > 0 => Ok(Some(before)),
        _ => Err(ApiError::bad_request("invalid_before").saying(
            "before must be a positive sequence number: ?before= is the seq of the last row already \
             drawn, and the answer is the older rows",
        )),
    }
}

/// Parse `?from=` or `?to=`: a required whole Unix-millisecond moment, or the 400 naming the rule.
fn journal_day_moment(
    text: Option<&str>,
    field: &str,
    code: &'static str,
    saying: &'static str,
) -> Result<u64, ApiError> {
    let sentence = format!("{field} is required: {saying}, a whole number of Unix milliseconds");
    let Some(text) = text else {
        return Err(ApiError::bad_request(code).saying(sentence));
    };
    text.parse::<u64>()
        .map_err(|_| ApiError::bad_request(code).saying(sentence))
}

/// The window object inside the target's document, when it is one.
fn journal_facts(body: &Value) -> Option<JournalFacts> {
    let rows = body
        .get("rows")?
        .as_array()?
        .iter()
        .filter_map(machine_row)
        .collect();
    Some(JournalFacts {
        journal: body.get("journal")?.as_bool()?,
        oldest_seq: body.get("oldest_seq")?.as_u64()?,
        last_seq: body.get("last_seq")?.as_u64()?,
        rows,
        more: body.get("more")?.as_bool()?,
    })
}

/// One row of the machine's record, field by field, or `None` when it lacks its own identity.
fn machine_row(row: &Value) -> Option<MachineRow> {
    Some(MachineRow {
        seq: row.get("seq")?.as_u64()?,
        ts: row.get("ts")?.as_str()?.to_owned(),
        kind: row.get("type")?.as_str()?.to_owned(),
        trace: row.get("trace").and_then(Value::as_str).map(str::to_owned),
        tool: row.get("tool").and_then(Value::as_str).map(str::to_owned),
        ok: row.get("ok").and_then(Value::as_bool),
        reason: row
            .get("reason")
            .and_then(Value::as_str)
            .map(str::to_owned),
        door: row.get("door").and_then(Value::as_str).map(str::to_owned),
        payload_bytes: row.get("payload_bytes").and_then(Value::as_u64),
    })
}

/// The day's facts, field by field, or `None` when the answer is not the shape the route serves.
fn journal_day_facts(body: &Value) -> Option<JournalDayFacts> {
    Some(JournalDayFacts {
        journal: body.get("journal")?.as_bool()?,
        day_start_ms: body.get("day_start_ms")?.as_u64()?,
        day_end_ms: body.get("day_end_ms")?.as_u64()?,
        oldest_seq: body.get("oldest_seq")?.as_u64()?,
        oldest_ts: body
            .get("oldest_ts")
            .and_then(Value::as_str)
            .map(str::to_owned),
        last_seq: body.get("last_seq")?.as_u64()?,
        scanned: body.get("scanned")?.as_u64()?,
        more: body.get("more")?.as_bool()?,
        calls: day_calls(body.get("calls")?)?,
    })
}

/// The five doors' counts, each one a pair of whole numbers.
fn day_calls(value: &Value) -> Option<DayCalls> {
    let count = |door: &str| -> Option<DayCallCount> {
        let entry = value.get(door)?;
        Some(DayCallCount {
            calls: entry.get("calls")?.as_u64()?,
            failed: entry.get("failed")?.as_u64()?,
        })
    };
    Some(DayCalls {
        console: count("console")?,
        panel: count("panel")?,
        mesh: count("mesh")?,
        loopback: count("loopback")?,
        unknown: count("unknown")?,
    })
}

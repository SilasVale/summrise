//! The audit and journal read routes: the operator's own log window and range export
//! (`/audit`, `/audit/export`, `/audit/source`, `/audit/day`), the join across the two records
//! (`/audit/join`), the machine journal's own read and day count (`/journal/read`,
//! `/journal/day`), the remembered screen capture (`/activity/shot/:device/:id`), and the
//! unauthenticated-refusal log (`/denials`).
//!
//! Split from `http.rs` (R1 third cut) as the seam map's audit/journal cluster: one contiguous
//! day handler sank into the fleet section, the rest is the contiguous block from the log query
//! shapes to `list_denials`. The router in `http.rs` still owns every path registration; this
//! module owns only the handler bodies and their wire shapes. Its reach into the parent is
//! read-only plus the shared seams every operator route uses: `AppState` and the `OperatorSession`
//! gate, `ApiError`, and the MCP tagged-exchange helpers (`journal_exchange` walks the same
//! transaction fallback the proxy uses, so those helpers stay in the parent and are imported).
//! The handlers and the query/day shapes in their signatures are `pub(super)` because the router
//! in the parent module registers them.
//!
//! Its cuts so far: the log window, day, source and export routes (`audit/log.rs`, their handlers
//! re-exported here so the router keeps reading `audit::<handler>`), the journal exchange both
//! journal-reading routes ask through (`audit/exchange.rs`), and the join (`audit/join.rs`).

use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::channels::Reply;
use crate::workspace::{WS_AUDIT_DENIED, WS_CAPTURE_DENIED};

use super::reply::{error_code, error_message, tool_result, tool_text};
use super::tools::LiveToolsError;
use super::{audit_device_id, owned_address, unknown_device, ApiError, AppState, OperatorSession};

use self::exchange::{journal_exchange, journal_txn_failure};
pub(super) use self::join::audit_join;
use self::log::log_limit;
pub(super) use self::log::{audit_day, audit_source, export_audit, list_audit, LogQuery};

/// The console-owned journal exchange both journal-reading routes ask through:
/// `http/audit/exchange.rs`.
mod exchange;
/// The audit/journal join (`/audit/join`) and its wire shapes: `http/audit/join.rs`.
mod join;
/// The audit log's read routes (`/audit*`) and their query shapes: `http/audit/log.rs`.
mod log;

/// The most rows one read may ask a machine to summarise.
///
/// The page draws one window of the machine's record, and this is the window: the device accepts
/// exactly this many, so the console states the bound itself rather than relaying a device's refusal.
/// A larger read would make the console hold an unbounded slice of another machine's journal.
const MAX_JOURNAL_ROWS: usize = 200;

/// The longest range `/journal/day` will ask a machine to count.
///
/// A local day is 23–25 hours and the page's cut-based block is 24; the bound is the device's own,
/// stated here first so the operator reads one sentence about one request.
const MAX_DAY_SPAN_MS: u64 = 26 * 60 * 60 * 1000;

/// The `?device=&before=&limit=` shape `/journal/read` reads.
///
/// `before` and `limit` are strings so a malformed value is this service's JSON refusal with a
/// sentence, not axum's plain-text query rejection. `before` is the `seq` of the last row the page
/// already drew; absent means the page asks for the newest rows.
#[derive(Deserialize)]
pub(super) struct JournalReadQuery {
    device: Option<String>,
    before: Option<String>,
    limit: Option<String>,
}

/// The `?device=&from=&to=` shape `/journal/day` reads.
///
/// Both moments are strings so a malformed value is this service's JSON refusal with a sentence,
/// not axum's plain-text query rejection. The device keeps no timezone: the console names the two
/// instants of the day it counts.
#[derive(Deserialize)]
pub(super) struct JournalDayQuery {
    device: Option<String>,
    from: Option<String>,
    to: Option<String>,
}

/// `GET /journal/read?device=&before=&limit=`: the window the machine's own journal holds.
///
/// Activity is drawn from two records. The console's audit is what came through the proxy; the
/// machine's journal is everything the machine ran, including the calls that never reached the
/// console at all. Only the machine can summarise the second, so this route asks its own
/// `journal.read` over the channel and relays the window, one bounded page at a time.
///
/// **IT WRITES NO AUDIT LINE AND NO LIVE EVENT**, for the join's reason: a read about the window the
/// page draws must not grow that window. The frame still carries a trace the console minted, so the
/// relay drops the `call.*` pair the machine writes for the read.
pub(super) async fn journal_read(
    State(app): State<AppState>,
    _: OperatorSession,
    Query(query): Query<JournalReadQuery>,
) -> Response {
    let Some(presented) = query.device else {
        return ApiError::bad_request("device_required")
            .saying("name the machine whose journal to read; ?device= takes its id")
            .into_response();
    };
    let Some(device_id) = audit_device_id(&presented) else {
        return unknown_device(&presented).into_response();
    };
    // A journal cursor is address-shaped: an id this workspace does not hold - another
    // workspace's row or none at all - gets the same 404 and no rows; the registry is keyed by
    // (owner, id), so there is nothing here to tell the two apart.
    if let Err(error) = owned_address(&app, &device_id, WS_AUDIT_DENIED) {
        return error.into_response();
    }
    let limit = match journal_limit(query.limit.as_deref()) {
        Ok(limit) => limit,
        Err(error) => return error.into_response(),
    };
    let before = match journal_before(query.before.as_deref()) {
        Ok(before) => before,
        Err(error) => return error.into_response(),
    };

    let outcome = read_journal_rows(&app, &device_id, before, limit).await;
    let mut view = JournalReadView {
        device: device_id.clone(),
        journal: false,
        oldest_seq: 0,
        last_seq: 0,
        rows: Vec::new(),
        more: false,
        // The moment the answer was built, on the console's clock: it dates the read, not the rows
        // the machine recorded, whose own times are in each row's `ts`.
        read_at_ms: (app.now)(),
        unknown: false,
        reason: None,
    };
    match outcome {
        Ok(window) => {
            view.journal = window.journal;
            view.oldest_seq = window.oldest_seq;
            view.last_seq = window.last_seq;
            view.rows = window.rows;
            view.more = window.more;
        }
        Err(JournalUnreadable::Transport(error)) => {
            return error.refusal(&app, &device_id).into_response();
        }
        Err(JournalUnreadable::Refused(response)) => return *response,
        // A machine that answered but could not answer THIS question leaves the window unanswered.
        // The page draws no claim about a record it could not read, and `reason` is for the operator
        // and the tests; the page reads `unknown` alone. **AN EMPTY WINDOW HERE WOULD BE DRAWN AS
        // "THE MACHINE RECORDED NOTHING"**, which is the one thing this route must not say.
        Err(JournalUnreadable::Unanswered(reason)) => {
            view.unknown = true;
            view.reason = Some(reason);
        }
    }
    Json(view).into_response()
}

/// `GET /journal/day?device=&from=&to=`: the machine's own count of a day.
///
/// The console's day sentence counts its audit; a client may call the machine directly, and those
/// calls exist only in its journal. A page of rows cannot answer for a day, so this route asks for
/// the aggregate — per-door call and failure counts inside the range — and merges it into the
/// sentence. **IT WRITES NO AUDIT LINE AND NO LIVE EVENT**, and its frame carries a minted trace so
/// the relay drops the pair the read provokes.
pub(super) async fn journal_day(
    State(app): State<AppState>,
    _: OperatorSession,
    Query(query): Query<JournalDayQuery>,
) -> Response {
    let Some(presented) = query.device else {
        return ApiError::bad_request("device_required")
            .saying("name the machine whose day to count; ?device= takes its id")
            .into_response();
    };
    let Some(device_id) = audit_device_id(&presented) else {
        return unknown_device(&presented).into_response();
    };
    // A journal cursor is address-shaped: an id this workspace does not hold - another
    // workspace's row or none at all - gets the same 404 and no rows; the registry is keyed by
    // (owner, id), so there is nothing here to tell the two apart.
    if let Err(error) = owned_address(&app, &device_id, WS_AUDIT_DENIED) {
        return error.into_response();
    }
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

    let outcome = read_journal_day(&app, &device_id, from, to).await;
    let mut view = JournalDayView {
        device: device_id.clone(),
        journal: false,
        day_start_ms: from,
        day_end_ms: to,
        oldest_seq: 0,
        oldest_ts: None,
        last_seq: 0,
        scanned: 0,
        more: false,
        calls: DayCalls::zero(),
        // The moment the answer was built, on the console's clock: it dates the read, not the calls
        // the machine counted.
        read_at_ms: (app.now)(),
        unknown: false,
        reason: None,
    };
    match outcome {
        Ok(day) => {
            view.journal = day.journal;
            view.day_start_ms = day.day_start_ms;
            view.day_end_ms = day.day_end_ms;
            view.oldest_seq = day.oldest_seq;
            view.oldest_ts = day.oldest_ts;
            view.last_seq = day.last_seq;
            view.scanned = day.scanned;
            view.more = day.more;
            view.calls = day.calls;
        }
        Err(JournalUnreadable::Transport(error)) => {
            return error.refusal(&app, &device_id).into_response();
        }
        Err(JournalUnreadable::Refused(response)) => return *response,
        // A machine that answered but could not answer THIS question leaves the day unanswered. The
        // page draws no claim about a day it could not read, and never a zero it did not measure.
        Err(JournalUnreadable::Unanswered(reason)) => {
            view.unknown = true;
            view.reason = Some(reason);
        }
    }
    Json(view).into_response()
}

/// One day as `/journal/day` serves it: the fixed wire contract the page reads.
///
/// `device` is the canonical id, and `read_at_ms` is the console's clock when the answer was built.
/// `scanned` and `more` are the read's bounds, so a page can say "at least" when the machine's scan
/// was cut rather than print a precise number the machine did not prove.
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

/// One door's count inside a day: the calls that finished and how many of them failed.
#[derive(serde::Serialize, Clone, Copy)]
struct DayCallCount {
    calls: u64,
    failed: u64,
}

/// The five doors a journal row can name; an unrecognized door is `unknown`.
#[derive(serde::Serialize)]
struct DayCalls {
    console: DayCallCount,
    panel: DayCallCount,
    mesh: DayCallCount,
    loopback: DayCallCount,
    unknown: DayCallCount,
}

impl DayCalls {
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

/// One window as `/journal/read` serves it: the fixed wire contract the page reads.
///
/// `device` is the canonical id, not the one the caller presented, so the page's own key matches the
/// audit lines' `device_id`. `read_at_ms` is the console's clock when the answer was built.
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
///
/// Every optional field is omitted rather than defaulted when the device did not send the type the
/// contract names, because a page reading `ok` as a boolean or `seq` as a number must never be handed
/// a string or a blank. `payload_bytes` says how much the row's payload held — the only fact about a
/// payload this route relays.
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

/// Why a window has no facts: the machine could not be reached, or answered something else.
enum JournalUnreadable {
    /// The machine could not be asked. This is a link failure, not an answer: it is refused with the
    /// same 503/504 sentence every other per-device read uses, so one silence reads one way.
    Transport(LiveToolsError),
    /// The console could not obtain the transaction the read needs; the device's own refusal is
    /// already rendered and crosses unchanged.
    Refused(Box<Response>),
    /// The device answered, and its answer is not a window: an older build that does not offer the
    /// tool, a refusal, or a result this console cannot read. The route answers 200 with `unknown`.
    Unanswered(&'static str),
}

/// Parse `?limit=`, or the 400 that names the rule it broke.
///
/// Missing means [`MAX_JOURNAL_ROWS`]: the page draws one window, and the newest page is what it
/// draws. The bound is the device's own, stated here first so the operator reads one sentence about
/// one request rather than a device refusal relayed through two layers.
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

/// Parse `?before=`: the sequence of the last row the page already drew, or `None` for the newest.
///
/// A sequence number starts at one, so zero names no row; a page that asks for rows before it would
/// otherwise get an empty window that reads as "the machine recorded nothing".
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

/// Parse `?from=` or `?to=`: a whole Unix-millisecond moment, or the 400 that names the rule.
///
/// The two fields have their own error codes because a page that asked badly should learn which end
/// of the range it asked badly about. The moment is required: a day without a start is not a range.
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

/// Ask the machine's `journal.read` for one window: the row count, and the exclusive cursor when the
/// page is paging older than a row it already drew.
async fn read_journal_rows(
    app: &AppState,
    device_id: &str,
    before: Option<u64>,
    limit: usize,
) -> Result<JournalFacts, JournalUnreadable> {
    let mut arguments = json!({ "limit": limit });
    if let Some(before) = before {
        arguments["before_seq"] = json!(before);
    }
    let body = ask_journal(app, device_id, "journal.read", arguments).await?;
    journal_facts(&body).ok_or(JournalUnreadable::Unanswered("malformed"))
}

/// Ask the machine's `journal.day` for the day's per-door counts.
async fn read_journal_day(
    app: &AppState,
    device_id: &str,
    from: u64,
    to: u64,
) -> Result<JournalDayFacts, JournalUnreadable> {
    let body = ask_journal(
        app,
        device_id,
        "journal.day",
        json!({ "day_start_ms": from, "day_end_ms": to }),
    )
    .await?;
    journal_day_facts(&body).ok_or(JournalUnreadable::Unanswered("malformed"))
}

/// Ask one of the journal's read tools over the machine's channel, under the operator's own scope.
///
/// Not through `proxy_reply`: that path is the operator's proxied call, and it writes the audit
/// line and the live event these reads must not write. The frame is built here, with a minted trace
/// so the machine's journal pair for it is recognised by the relay and not drawn twice.
async fn ask_journal(
    app: &AppState,
    device_id: &str,
    tool: &'static str,
    arguments: Value,
) -> Result<Value, JournalUnreadable> {
    // A registered but disconnected device is offline now; asking the channel would wait out the
    // reconnect bound before saying the same thing.
    if !app
        .channels
        .online_for(&app.principal().workspace, device_id)
    {
        return Err(JournalUnreadable::Transport(LiveToolsError::Unavailable));
    }

    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": tool, "arguments": arguments },
    });
    let reply = match journal_exchange(app, device_id, request).await {
        Ok(reply) => reply,
        Err(error) => return Err(journal_txn_failure(error)),
    };

    let Reply::Result(_) = reply else {
        // A JSON-RPC error is the device's answer. It is how a build that predates the tool says so,
        // and the page must read that as unknown rather than as a machine that recorded nothing.
        return Err(JournalUnreadable::Unanswered(journal_refusal(&reply, tool)));
    };
    // MCP carries a tool-level failure inside a successful exchange: a result with `isError: true`
    // and the reason in its text. That is a refusal, not a body this console failed to parse, and
    // the text is a sentence rather than the document.
    if tool_result(&reply)
        .and_then(|result| result.get("isError"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        return Err(JournalUnreadable::Unanswered("refused"));
    }
    let text = tool_text(&reply).ok_or(JournalUnreadable::Unanswered("malformed"))?;
    serde_json::from_str(text).map_err(|_| JournalUnreadable::Unanswered("malformed"))
}

fn journal_refusal(reply: &Reply, tool: &str) -> &'static str {
    let names_a_missing_tool = error_message(reply).is_some_and(|message| {
        let message = message.to_ascii_lowercase();
        message.contains(&tool.to_ascii_lowercase())
            && (message.contains("unknown tool") || message.contains("no such tool"))
    });
    if error_code(reply) == Some(-32601) || names_a_missing_tool {
        "unknown_tool"
    } else {
        "refused"
    }
}

/// The device's day, field by field, or `None` when the answer is not the shape the route serves.
///
/// Every field is required: a missing `calls` would otherwise become five zeros and the page would
/// print a precise day the machine never measured. `oldest_ts` is optional because a journal that
/// retained nothing has no oldest moment to name.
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

/// The window object inside a `tools/call` answer's first text item, when it is one.
///
/// The four envelope facts are required, because a missing `rows` would otherwise become an empty
/// window and the page would draw that answer as a machine with nothing retained. The rows inside it
/// are read one field at a time: each field is copied only when it has the type the contract names,
/// and a row with no `seq`, `ts` or `type` is dropped rather than drawn as blanks.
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
        reason: row.get("reason").and_then(Value::as_str).map(str::to_owned),
        door: row.get("door").and_then(Value::as_str).map(str::to_owned),
        payload_bytes: row.get("payload_bytes").and_then(Value::as_u64),
    })
}

/// `GET /activity/shot/:device/:id`: one remembered screen capture, exactly as the device sent it.
///
/// The event's `evidence.shot` names this path, and the operator's session is the gate: the image is
/// their own screen, so an unauthenticated read gets no bytes. An id that was never stored, has been
/// evicted, or belongs to another device is a JSON 404 — a page can say "this frame is gone" instead
/// of drawing a broken image.
pub(super) async fn activity_shot(
    State(app): State<AppState>,
    _: OperatorSession,
    Path((device_id, image_id)): Path<(String, String)>,
) -> Response {
    // The id in the path is a guess, not a credential: only the owning workspace may resolve it.
    if let Err(error) = app.device_for(&app.principal(), &device_id, WS_CAPTURE_DENIED) {
        return error.into_response();
    }
    match app
        .captures
        .get_for(&device_id, &image_id, &app.principal().workspace)
    {
        Some(png) => (
            [
                (
                    header::CONTENT_TYPE,
                    axum::http::HeaderValue::from_static("image/png"),
                ),
                (
                    header::CACHE_CONTROL,
                    axum::http::HeaderValue::from_static("private, max-age=60"),
                ),
            ],
            axum::body::Bytes::copy_from_slice(&png),
        )
            .into_response(),
        None => ApiError::not_found("shot_not_found").into_response(),
    }
}

/// `GET /denials`: unauthenticated refusals, newest first, one JSON line each.
///
/// Operator-only and read-only. The log's write path keeps its rate limit, cap and rotation; this
/// reads it under the same append lock, so a concurrent write is not torn.
pub(super) async fn list_denials(
    State(app): State<AppState>,
    _: OperatorSession,
    Query(query): Query<LogQuery>,
) -> Result<Json<Vec<Value>>, ApiError> {
    Ok(Json(app.denials.newest(log_limit(query.limit)?).await))
}

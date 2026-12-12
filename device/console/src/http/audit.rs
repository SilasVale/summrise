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

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::channels::{Reply, RequestAuth, RequestError};
use crate::workspace::{WS_AUDIT_DENIED, WS_CAPTURE_DENIED};
use summrise_core::WORKING_TXN_ARG;

use super::begin::begin_refusal;
use super::reply::{error_code, error_message, tool_result, tool_text};
use super::tools::LiveToolsError;
use super::{
    audit_device_id, device_txn, forget_console_txn, operator_scope, owned_address,
    request_arguments_mut, transaction_gone, unknown_device, ApiError, AppState, OperatorSession,
    TxnUnavailable,
};

/// How many log lines `GET /audit` and `GET /denials` return when the caller names no limit.
const DEFAULT_LOG_LIMIT: usize = 100;

/// The largest limit the log routes honor: an operator reading an index must not make the console
/// hold an unbounded slice of it.
const MAX_LOG_LIMIT: usize = 1000;

/// `GET /audit/day`: the local calendar day's counts, by the page's four buckets.
#[derive(serde::Deserialize)]
pub(super) struct AuditDayQuery {
    /// One machine's day; absent is the fleet's, including lines that name no device.
    device: Option<String>,
}

/// One day as the route serves it: the same numbers the hub's sentence and Activity's header read,
/// so two surfaces of one day cannot count two different sets of lines.
#[derive(serde::Serialize)]
pub(super) struct DaySummary {
    client_calls: u64,
    failed: u64,
    console: u64,
    console_failed: u64,
    poll: u64,
    poll_failed: u64,
    unattributed: u64,
    unattributed_failed: u64,
    /// **THE MIDNIGHT THIS ANSWER CUT AT (the forty-fourth list).** The page's timeline grouped its
    /// rows into days at the BROWSER's midnight while this read cut at the CONSOLE HOST's; they
    /// agree only when both are the same zone. Publishing the moment lets the timeline label the
    /// interval the count is of, on any browser.
    day_start_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    since_ms: Option<u64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    bounded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    scan_limit: Option<usize>,
    /// How many lines the backwards scan examined. The day is bounded by lines, and this is the
    /// cost the bound paid: a live day is the number of lines after midnight, not the whole file.
    lines_read: usize,
}

/// `GET /audit/day?device=`: the local calendar day, counted from the file rather than from the
/// newest window.
///
/// A line at local midnight or later is today; the scan stops at the first older line. A file that
/// starts after midnight (one rotation keeps the older generation) is partial, and the answer says
/// `since_ms` instead of presenting it as the whole day. A scan that hits its line bound says so.
pub(super) async fn audit_day(
    State(app): State<AppState>,
    _: OperatorSession,
    Query(query): Query<AuditDayQuery>,
) -> Json<DaySummary> {
    let read = app.audit.day((app.now)()).await;
    let day = match query.device.as_deref() {
        Some(device) => read.devices.get(device).copied().unwrap_or_default(),
        None => read.all,
    };
    Json(DaySummary {
        client_calls: day.client_calls,
        failed: day.failed,
        console: day.console,
        console_failed: day.console_failed,
        poll: day.poll,
        poll_failed: day.poll_failed,
        unattributed: day.unattributed,
        unattributed_failed: day.unattributed_failed,
        day_start_ms: read.day_start_ms,
        since_ms: read.since_ms,
        bounded: read.bounded,
        scan_limit: read.bounded.then_some(crate::audit::DAY_SCAN_LIMIT),
        lines_read: read.lines_read,
    })
}

/// The `?limit=` shape shared by the two log routes.
///
/// `limit` is a string here so a malformed value is this service's JSON refusal rather than axum's
/// plain-text query rejection.
#[derive(Deserialize)]
pub(super) struct LogQuery {
    limit: Option<String>,
}

/// The `?limit=&device=` shape `/audit` reads, and the optional `?from=&to=` range.
///
/// `device` is optional on purpose: without it the route is the fleet-wide window it has always
/// been, and a page that names one machine reads that machine's own newest lines instead. `from`
/// and `to` arrive together or not at all: one endpoint is not a range.
#[derive(Deserialize)]
pub(super) struct AuditQuery {
    limit: Option<String>,
    device: Option<String>,
    from: Option<String>,
    to: Option<String>,
}

/// What `/audit` was asked to answer: the newest window, or a chosen range.
enum AuditWindow {
    Newest,
    /// `[from_ms, to_ms)`.
    Range {
        from_ms: u64,
        to_ms: u64,
    },
}

/// Parse the range pair. Both absent is the window this route has always served; anything else
/// must name a moment twice and the second must be later than the first.
fn audit_window(from: Option<&str>, to: Option<&str>) -> Result<AuditWindow, ApiError> {
    let invalid = || ApiError::bad_request("invalid_range");
    match (from, to) {
        (None, None) => Ok(AuditWindow::Newest),
        (Some(from), Some(to)) => {
            let from_ms = from.parse::<u64>().map_err(|_| invalid())?;
            let to_ms = to.parse::<u64>().map_err(|_| invalid())?;
            // `[from, to)` is empty at equality and reversed after it; neither is a range a caller
            // can mean, and a page that asks for one has a bug worth naming.
            if from_ms >= to_ms {
                return Err(invalid());
            }
            Ok(AuditWindow::Range { from_ms, to_ms })
        }
        _ => Err(invalid()),
    }
}

/// A range's answer: the lines, and the facts the page needs to state the bounds it drew.
///
/// An object rather than the bare array `/audit` has always served: a range's answer has to say
/// whether the scan bound cut it and where the file's coverage starts, and an array cannot carry
/// either without making every line the envelope. A request with no `from`/`to` keeps the array.
#[derive(serde::Serialize)]
struct AuditRangeView {
    lines: Vec<Value>,
    /// How many lines the backwards scan examined. The cost, not a count of matches.
    lines_read: usize,
    /// The moment coverage starts at, when the current file starts after `from`.
    #[serde(skip_serializing_if = "Option::is_none")]
    since_ms: Option<u64>,
    /// The scan stopped at its line bound before reaching `from`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    bounded: bool,
    /// The bound's size, named when it was hit.
    #[serde(skip_serializing_if = "Option::is_none")]
    scan_limit: Option<usize>,
    /// The range held more matching lines than `limit`; `lines` is its newest prefix.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    at_limit: bool,
}

/// The clamped limit both log routes read.
///
/// Missing means [`DEFAULT_LOG_LIMIT`]; a value above [`MAX_LOG_LIMIT`] is clamped, because neither
/// index is an unbounded read.
fn log_limit(limit: Option<String>) -> Result<usize, ApiError> {
    let limit = match limit {
        None => DEFAULT_LOG_LIMIT,
        Some(text) => text
            .parse::<usize>()
            .map_err(|_| ApiError::bad_request("invalid_limit"))?,
    };

    Ok(limit.min(MAX_LOG_LIMIT))
}

/// `GET /audit/source`: the file the audit reads, its size and the moments its lines span.
///
/// A separate route rather than fields on `/audit`: that answer is a bare array of lines and the
/// page reads it as one. This fact is about the reader, not about a window or a day, so neither
/// route's answer has to become about both. Every figure comes from the file or from the writer's
/// configuration; what could not be read is omitted rather than served as zero.
pub(super) async fn audit_source(
    State(app): State<AppState>,
    _: OperatorSession,
) -> Json<crate::jsonl::SourceFacts> {
    Json(app.audit.source().await)
}

/// `GET /audit`: the operator's own actions, newest first, one JSON line each.
///
/// `?device=` narrows the read to one machine's lines. The filter runs during the scan, not over a
/// pre-cut fleet window, so another machine's traffic cannot push this machine's lines out.
///
/// `?from=&to=` answers a time range instead of the newest window: the lines whose `ts_ms` is in
/// `[from, to)`, newest first, from the current file's backwards scan. The answer is an object that
/// states the scan's bound and where coverage starts; no `from`/`to` keeps the bare array this route
/// has always served.
pub(super) async fn list_audit(
    State(app): State<AppState>,
    _: OperatorSession,
    Query(query): Query<AuditQuery>,
) -> Result<Response, ApiError> {
    let limit = log_limit(query.limit)?;
    let window = audit_window(query.from.as_deref(), query.to.as_deref())?;
    match window {
        AuditWindow::Newest => {
            let lines = match query.device.as_deref() {
                Some(device) => app.audit.newest_for(device, limit).await,
                None => app.audit.newest(limit).await,
            };
            Ok(Json(with_sentences(lines)).into_response())
        }
        AuditWindow::Range { from_ms, to_ms } => {
            let read = app.audit.range(from_ms, to_ms).await;
            // The device is a selection over the range the scan read, not part of the scan's cut:
            // `/audit/day?device=` selects the same way from the day it read.
            let mut lines: Vec<Value> = read
                .lines
                .into_iter()
                .filter(|line| match query.device.as_deref() {
                    Some(device) => line.get("device_id").and_then(Value::as_str) == Some(device),
                    None => true,
                })
                .collect();
            // The window's limit is the page's draw size, not the range's definition: say when it
            // cut the answer rather than serving the newest prefix as the whole range.
            let at_limit = lines.len() > limit;
            lines.truncate(limit);
            Ok(Json(AuditRangeView {
                lines: with_sentences(lines),
                lines_read: read.lines_read,
                since_ms: read.since_ms,
                bounded: read.bounded,
                scan_limit: read.bounded.then_some(crate::audit::DAY_SCAN_LIMIT),
                at_limit,
            })
            .into_response())
        }
    }
}

/// `GET /audit/export?from=&to=&device=`: one answered range as a JSON Lines download.
///
/// The body is the range query's own lines — the same selection, the same `sentence` field — in
/// chronological order: the table draws newest first because a person reads the present at the top,
/// and a file is read oldest first because it is a history. The filename names the two requested
/// bounds and, when one machine was asked for, its short id. `X-Audit-Range` states the bounds, and
/// `X-Audit-Since` states the moment the current file's coverage begins when the range starts older
/// than the file. A range the 50,000-line scan bound cannot prove is `413` with `X-Audit-Bounded`
/// naming the bound: a file that begins in the middle of its own range would be a partial history
/// wearing the range's name, so it is refused rather than shortened without a word.
pub(super) async fn export_audit(
    State(app): State<AppState>,
    _: OperatorSession,
    Query(query): Query<AuditQuery>,
) -> Response {
    let window = match audit_window(query.from.as_deref(), query.to.as_deref()) {
        Ok(AuditWindow::Range { from_ms, to_ms }) => (from_ms, to_ms),
        // An export is a file with a name and two bounds; the newest window has neither. A caller
        // that asks for one is told that a range is two moments, exactly as `/audit` answers it.
        Ok(AuditWindow::Newest) => {
            return ApiError::bad_request("invalid_range").into_response();
        }
        Err(error) => return error.into_response(),
    };
    let (from_ms, to_ms) = window;
    let from = match export_instant(from_ms) {
        Ok(from) => from,
        Err(error) => return error.into_response(),
    };
    let to = match export_instant(to_ms) {
        Ok(to) => to,
        Err(error) => return error.into_response(),
    };

    let read = app.audit.range(from_ms, to_ms).await;
    let range_header = format!("from={from_ms}; to={to_ms}");
    if read.bounded {
        let message = format!(
            "the range needs more than the {}-line scan bound; ask for a narrower range",
            thousands(crate::audit::DAY_SCAN_LIMIT)
        );
        let mut response = (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({ "error": "range_too_large", "message": message })),
        )
            .into_response();
        insert_audit_header(response.headers_mut(), "x-audit-range", &range_header);
        insert_audit_header(
            response.headers_mut(),
            "x-audit-bounded",
            &crate::audit::DAY_SCAN_LIMIT.to_string(),
        );
        return response;
    }
    let since_ms = read.since_ms;
    let mut lines: Vec<Value> = read
        .lines
        .into_iter()
        .filter(|line| match query.device.as_deref() {
            Some(device) => line.get("device_id").and_then(Value::as_str) == Some(device),
            None => true,
        })
        .collect();
    // The scan reads backwards, so the vector is newest first; reversing puts the file in the order
    // a history is read without re-sorting equal moments, which keeps the file's own order.
    lines.reverse();
    let lines = with_sentences(lines);
    let mut body = String::new();
    for line in &lines {
        body.push_str(&line.to_string());
        body.push('\n');
    }

    let mut response = (StatusCode::OK, body).into_response();
    let filename = export_filename(from, to, query.device.as_deref());
    insert_audit_header(
        response.headers_mut(),
        header::CONTENT_TYPE.as_str(),
        "application/x-ndjson",
    );
    insert_audit_header(
        response.headers_mut(),
        header::CONTENT_DISPOSITION.as_str(),
        &format!("attachment; filename=\"{filename}\""),
    );
    insert_audit_header(response.headers_mut(), "x-audit-range", &range_header);
    if let Some(since_ms) = since_ms {
        insert_audit_header(
            response.headers_mut(),
            "x-audit-since",
            &since_ms.to_string(),
        );
    }
    response
}

/// A moment the export can name, or the range refusal when the number is not one.
///
/// The query parses `u64`; chrono names an instant as `i64` milliseconds, and a number outside that
/// range is not a date any filename could state. Refusing it keeps the filename from inventing one.
fn export_instant(ms: u64) -> Result<chrono::DateTime<chrono::Utc>, ApiError> {
    use chrono::{TimeZone, Utc};

    let ms = i64::try_from(ms).map_err(|_| ApiError::bad_request("invalid_range"))?;
    Utc.timestamp_millis_opt(ms)
        .single()
        .ok_or_else(|| ApiError::bad_request("invalid_range"))
}

/// The download's filename: `summrise-audit-<from>_to_<to>[_<device short>].ndjson`.
///
/// The moments are basic ISO 8601 in UTC, milliseconds kept, so two ranges inside one second do not
/// share a name. Colons are not legal in a Windows filename; the basic form has none.
fn export_filename(
    from: chrono::DateTime<chrono::Utc>,
    to: chrono::DateTime<chrono::Utc>,
    device: Option<&str>,
) -> String {
    let compact = |at: chrono::DateTime<chrono::Utc>| {
        format!(
            "{}.{:03}Z",
            at.format("%Y%m%dT%H%M%S"),
            at.timestamp_subsec_millis()
        )
    };
    let suffix = device
        .and_then(export_device_short)
        .map(|short| format!("_{short}"))
        .unwrap_or_default();
    format!(
        "summrise-audit-{}_to_{}{suffix}.ndjson",
        compact(from),
        compact(to)
    )
}

/// The device's short id as a filename part: its first twelve characters while they are the
/// canonical id's alphabet. A caller-supplied string outside that alphabet is not put in a name the
/// browser writes to disk.
fn export_device_short(device: &str) -> Option<String> {
    let short: String = device.chars().take(12).collect();
    (!short.is_empty()
        && short
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-'))
    .then_some(short)
}

/// Put one ASCII header on a response. Every value here is built from numbers or a sanitised device
/// id, so a value the type rejects is a bug in this file, not a caller's input.
fn insert_audit_header(headers: &mut HeaderMap, name: &'static str, value: &str) {
    let value = HeaderValue::from_str(value).expect("an audit export header is ASCII");
    headers.insert(name, value);
}

/// `50000` as `50,000`: the number a person reads in a refusal.
fn thousands(count: usize) -> String {
    let digits = count.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    grouped
}

/// The same sentence the live stream carries, so a fetched window and a streamed line read the
/// same way. A stored line never had the call's arguments, so this is the general sentence for its
/// kind rather than the call's own.
fn with_sentences(lines: Vec<Value>) -> Vec<Value> {
    lines
        .into_iter()
        .map(|mut line| {
            let sentence = crate::activity::line_sentence(&line);
            line["sentence"] = json!(sentence);
            line
        })
        .collect()
}

/// The most traces one join may ask about.
///
/// The page marks one Activity window and asks about the traces it drew, at most this many. The
/// device accepts a larger list than this, but nothing the console draws ever needs one: the bound
/// keeps a single read from asking a machine to scan for an unbounded set of names, and the refusal
/// is the console's own sentence rather than a device's.
const MAX_JOIN_TRACES: usize = 128;

/// The longest one trace may be. The console mints every trace on a proxied call, so a caller
/// asking about a longer string is not asking about a call this console recorded.
const MAX_JOIN_TRACE_CHARS: usize = 128;

/// The `?device=&traces=` shape `/audit/join` reads.
///
/// `traces` arrives as one comma-separated string because it is a GET whose answer is a read, and
/// repeated parameters would need a decoder this route does not have. The order is the caller's
/// and is kept: the device answers in it, and a page that renders the mark keeps its own order
/// too — the arrays are its own traces back, not a set.
#[derive(Deserialize)]
pub(super) struct JoinQuery {
    device: Option<String>,
    traces: Option<String>,
}

/// `GET /audit/join?device=&traces=`: which of these calls the machine's journal still holds.
///
/// One proxied call is two records that share `trace.call`: the console's audit line and the
/// machine's `call.started`/`call.finished|denied` pair. Only the machine can say which pairs its
/// journal still retains — an interval would be a guess, because a rotated journal is not
/// contiguous with a rotated audit file. So this route asks the device's own `journal.get` over
/// the channel, once per window, and relays the answer unchanged.
///
/// **IT WRITES NO AUDIT LINE AND NO LIVE EVENT.** A join is not an operator action; it is the page
/// asking a question about the window it is already drawing. A read that audited itself would grow
/// the very window it describes, and one Activity row per window would be the console narrating
/// its own reading. The frame still carries a trace the console minted, so the console's relay
/// drops the `call.*` pair the machine writes for the read — the machine's journal records that it
/// was read, and Activity does not grow a row for it.
pub(super) async fn audit_join(
    State(app): State<AppState>,
    _: OperatorSession,
    Query(query): Query<JoinQuery>,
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
    let traces = match join_traces(query.traces.as_deref().unwrap_or_default()) {
        Ok(traces) => traces,
        Err(error) => return error.into_response(),
    };
    let asked = traces.len();
    let outcome = read_journal_join(&app, &device_id, &traces).await;
    let mut view = JoinView {
        device: device_id.clone(),
        asked,
        joined: Vec::new(),
        missing: Vec::new(),
        unknown: false,
        journal: false,
        bounded: false,
        oldest_seq: 0,
        last_seq: 0,
        // The moment the answer was built, on the console's clock: it dates the read, not the
        // machine's journal, whose two ends are the seq bounds below.
        read_at_ms: (app.now)(),
        reason: None,
    };
    match outcome {
        Ok(facts) => {
            view.joined = facts.joined;
            view.missing = facts.missing;
            view.journal = facts.journal;
            view.bounded = facts.bounded;
            view.oldest_seq = facts.oldest_seq;
            view.last_seq = facts.last_seq;
        }
        Err(JoinUnreadable::Transport(error)) => {
            return error.refusal(&app, &device_id).into_response();
        }
        Err(JoinUnreadable::Refused(response)) => return *response,
        // A device that answered but could not answer THIS question leaves every row unanswered.
        // The page draws no claim about a machine it could not ask, and `reason` is for the operator
        // and the tests: the page ignores it and reads `unknown` alone.
        Err(JoinUnreadable::Unanswered(reason)) => {
            view.unknown = true;
            view.reason = Some(reason);
        }
    }
    Json(view).into_response()
}

/// One join as `/audit/join` serves it: the fixed wire contract the page reads.
///
/// `device` is the canonical id, not the one the caller presented, so the page's own key matches
/// the audit lines' `device_id`. `read_at_ms` is the console's clock when the answer was built;
/// it dates the read, not the machine's journal, whose bounds are `oldest_seq`/`last_seq`.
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

/// Why a join has no facts: the device could not be reached, or answered something else.
enum JoinUnreadable {
    /// The machine could not be asked. This is a link failure, not an answer: it is refused with the
    /// same 503/504 sentence every other per-device read uses, so one silence reads one way.
    Transport(LiveToolsError),
    /// The console could not obtain the transaction the read needs; the device's own refusal is
    /// already rendered and crosses unchanged.
    Refused(Box<Response>),
    /// The device answered, and its answer is not a join: an older build that does not offer the
    /// tool, or a result this console cannot read. The route answers 200 with `unknown`.
    Unanswered(&'static str),
}

/// Parse the comma-separated trace list, or the 400 that names the rule it broke.
///
/// The order is the caller's and duplicates are kept: the device answers in that order, and the page
/// deduplicates its own side because it is the page's window that repeats a trace. Every rule here
/// is a bound the device also enforces; the console states it first so the operator reads one
/// sentence about one request, not a device refusal relayed through two layers.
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

/// One console-owned journal read: untagged first on new devices, with the existing device-scope
/// tagged fallback only when an older device answers `txn_required`. Like the reads themselves, it
/// writes no audit line and no live row.
async fn journal_exchange(
    app: &AppState,
    device_id: &str,
    mut request: Value,
) -> Result<Reply, TxnUnavailable> {
    let scope = operator_scope(device_id);
    let auth = RequestAuth::Token(&scope);
    let mut trace = app.channels.mint_trace();
    let mut answer = journal_send(app, device_id, &request, &auth, &trace).await;
    if let Ok(reply) = &answer {
        let required = begin_refusal(reply).is_some_and(|message| message.contains("txn_required"));
        if required {
            let txn = tag_journal_request(app, device_id, &mut request).await?;
            trace = app.channels.mint_trace();
            answer = journal_send(app, device_id, &request, &auth, &trace).await;
            if let Ok(reply) = &answer {
                if let Some(stale) = txn.as_deref().filter(|_| transaction_gone(reply)) {
                    forget_console_txn(app, device_id, stale).await;
                    if let Some(arguments) = request_arguments_mut(&mut request) {
                        arguments.remove(WORKING_TXN_ARG);
                    }
                    trace = app.channels.mint_trace();
                    tag_journal_request(app, device_id, &mut request).await?;
                    answer = journal_send(app, device_id, &request, &auth, &trace).await;
                }
            }
        }
    }
    answer
}

/// Attach the console's device-scope transaction for an old device's journal fallback.
///
/// Journal reads are exempt in the current policy table, so `tag_request` deliberately leaves them
/// alone. This compatibility path asks for the same cached transaction directly and keeps the stale
/// transaction retry that the normal tagged exchange uses.
async fn tag_journal_request(
    app: &AppState,
    device_id: &str,
    request: &mut Value,
) -> Result<Option<String>, TxnUnavailable> {
    let Some(arguments) = request_arguments_mut(request) else {
        return Ok(None);
    };
    let txn = device_txn(app, device_id).await?;
    if let Some(txn) = &txn {
        arguments.insert(WORKING_TXN_ARG.to_owned(), json!(txn));
    }
    Ok(txn)
}

/// Send one journal read and bound the answer like every other console call.
async fn journal_send(
    app: &AppState,
    device_id: &str,
    request: &Value,
    auth: &RequestAuth<'_>,
    trace: &str,
) -> Result<Reply, TxnUnavailable> {
    match tokio::time::timeout(
        app.mcp_timeout,
        app.channels
            .request(device_id, request.clone(), auth, trace),
    )
    .await
    {
        Err(_) => Err(TxnUnavailable::Timeout),
        Ok(Err(error)) => Err(TxnUnavailable::Link(error)),
        Ok(Ok(reply)) => Ok(reply),
    }
}

/// Map a transaction-layer failure onto the journal reads' answer.
fn journal_txn_failure(error: TxnUnavailable) -> JournalUnreadable {
    match error {
        TxnUnavailable::Refused(response) => JournalUnreadable::Refused(response),
        TxnUnavailable::Timeout => JournalUnreadable::Transport(LiveToolsError::Timeout),
        TxnUnavailable::Link(RequestError::SendTimeout | RequestError::ReplyTimeout) => {
            JournalUnreadable::Transport(LiveToolsError::Timeout)
        }
        TxnUnavailable::Link(_) => JournalUnreadable::Transport(LiveToolsError::Unavailable),
    }
}

/// [`journal_txn_failure`] for the join's own error type.
fn join_txn_failure(error: TxnUnavailable) -> JoinUnreadable {
    match error {
        TxnUnavailable::Refused(response) => JoinUnreadable::Refused(response),
        TxnUnavailable::Timeout => JoinUnreadable::Transport(LiveToolsError::Timeout),
        TxnUnavailable::Link(RequestError::SendTimeout | RequestError::ReplyTimeout) => {
            JoinUnreadable::Transport(LiveToolsError::Timeout)
        }
        TxnUnavailable::Link(_) => JoinUnreadable::Transport(LiveToolsError::Unavailable),
    }
}

/// Ask the device's `journal.get` over its channel, under the operator's own scope.
///
/// Not through `proxy_reply`: that path is the operator's proxied call, and it writes the audit
/// line and the live event this read must not write. The frame is built here, with a minted trace so
/// the device's journal pair for it is recognised by the relay and not drawn twice.
async fn read_journal_join(
    app: &AppState,
    device_id: &str,
    traces: &[String],
) -> Result<JoinFacts, JoinUnreadable> {
    // A registered but disconnected device is offline now; asking the channel would wait out the
    // reconnect bound before saying the same thing.
    if !app
        .channels
        .online_for(&app.principal().workspace, device_id)
    {
        return Err(JoinUnreadable::Transport(LiveToolsError::Unavailable));
    }

    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": "journal.get", "arguments": { "traces": traces } },
    });
    let reply = match journal_exchange(app, device_id, request).await {
        Ok(reply) => reply,
        Err(error) => return Err(join_txn_failure(error)),
    };

    let Reply::Result(_) = reply else {
        // A JSON-RPC error is the device's answer. It is how a build that predates `journal.get`
        // says so, and the page must read that as unknown rather than as every row missing.
        return Err(JoinUnreadable::Unanswered(join_refusal(&reply)));
    };
    // MCP carries a tool-level failure inside a successful exchange: a result with `isError: true`
    // and the reason in its text. That is a refusal, not a body this console failed to parse, and
    // the text is a sentence rather than the join object.
    if tool_result(&reply)
        .and_then(|result| result.get("isError"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        return Err(JoinUnreadable::Unanswered("refused"));
    }
    join_facts(&reply).ok_or(JoinUnreadable::Unanswered("malformed"))
}

/// Which of the two refusals a device's JSON-RPC error is: the tool is absent, or it said no.
///
/// A build older than `journal.get` answers one of two ways: `-32601` when it does not dispatch
/// `tools/call` at all, or `-32602` with "unknown tool: journal.get" when it dispatches calls but
/// does not list this one. Both mean the machine was never able to answer; everything else — a
/// grant that does not cover the tool, a device that declined the read — is an answer that leaves
/// the question open. Both are `unknown`; only their `reason` differs.
fn join_refusal(reply: &Reply) -> &'static str {
    let names_a_missing_tool = error_message(reply).is_some_and(|message| {
        let message = message.to_ascii_lowercase();
        message.contains("unknown tool") || message.contains("no such tool")
    });
    if error_code(reply) == Some(-32601) || names_a_missing_tool {
        "unknown_tool"
    } else {
        "refused"
    }
}

/// The join object inside a `tools/call` answer's first text item, when it is one.
///
/// The device's text is a JSON object with the six facts below; every field is required, because a
/// missing `traces` or `missing` would otherwise become an empty array and the page would mark every
/// row as gone on a device that simply did not say.
fn join_facts(reply: &Reply) -> Option<JoinFacts> {
    let body: Value = serde_json::from_str(tool_text(reply)?).ok()?;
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

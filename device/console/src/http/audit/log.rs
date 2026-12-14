//! The audit log's read routes: the operator's own window and range export (`/audit`,
//! `/audit/export`, `/audit/source`) and the local day count (`/audit/day`).
//!
//! Split from `http/audit.rs` (its first cut): the handlers, the query and answer shapes in their
//! signatures, and the helpers only they use. `http/console.rs` still registers every path and
//! `http/audit.rs` re-exports the handlers, so no route or name moves.

use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::http::{ApiError, AppState, OperatorSession};

/// How many log lines `GET /audit` and `GET /denials` return when the caller names no limit.
const DEFAULT_LOG_LIMIT: usize = 100;

/// The largest limit the log routes honor: an operator reading an index must not make the console
/// hold an unbounded slice of it.
const MAX_LOG_LIMIT: usize = 1000;

/// `GET /audit/day`: the local calendar day's counts, by the page's four buckets.
#[derive(serde::Deserialize)]
pub(crate) struct AuditDayQuery {
    /// One machine's day; absent is the fleet's, including lines that name no device.
    device: Option<String>,
}

/// One day as the route serves it: the same numbers the hub's sentence and Activity's header read,
/// so two surfaces of one day cannot count two different sets of lines.
#[derive(serde::Serialize)]
pub(crate) struct DaySummary {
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
/// The day is the half-open `[local midnight, now)`: a line at midnight belongs to it, a line at
/// the read's own moment (or after it) does not - the same interval the page's `[from, to)`
/// range draws. The scan stops at the first older line. A file that starts after midnight (one
/// rotation keeps the older generation) is partial, and the answer says `since_ms` instead of
/// presenting it as the whole day. A scan that hits its line bound says so.
pub(crate) async fn audit_day(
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
pub(crate) struct LogQuery {
    pub(super) limit: Option<String>,
}

/// The `?limit=&device=` shape `/audit` reads, and the optional `?from=&to=` range.
///
/// `device` is optional on purpose: without it the route is the fleet-wide window it has always
/// been, and a page that names one machine reads that machine's own newest lines instead. `from`
/// and `to` arrive together or not at all: one endpoint is not a range.
#[derive(Deserialize)]
pub(crate) struct AuditQuery {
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
pub(super) fn log_limit(limit: Option<String>) -> Result<usize, ApiError> {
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
pub(crate) async fn audit_source(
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
pub(crate) async fn list_audit(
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
pub(crate) async fn export_audit(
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

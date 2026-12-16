//! The hub audit index's four read routes (S4b T1): `GET /audit`, `/audit/export`, `/audit/source`
//! and `/audit/day`.
//!
//! Ported from the console's `http/audit/log.rs` with the same query rules, limits, wire views,
//! download headers and refusals, reading the hub's own `<hub data>/audit.db` in-process. None of
//! these routes writes an audit row, a journal row or an ingress row: a read of the index never
//! grows it.
//!
//! - `/audit`: newest window (bare JSON array), or a `[from, to)` range object that states the
//!   scan's cost (`lines_read`), where coverage starts (`since_ms`), the bound and `at_limit`.
//! - `/audit/export`: a range as JSON Lines **oldest first**, the same lines/sentence as `/audit`,
//!   downloadable with `Content-Disposition` and `x-audit-range` / `x-audit-since`; a range the
//!   50,000-line scan bound cannot prove is `413 range_too_large` with `x-audit-bounded`. The
//!   bound counts scanned lines (the older row that proves the cut included): 50,000 in-range
//!   rows that are the oldest retained rows export, while the same 50,000 followed by any older
//!   retained row refuse, because the cut would be line 50,001.
//! - `/audit/source`: the file's name, size, span and cap (`audit.db`, `rotations: 0`).
//! - `/audit/day`: the local calendar day's page buckets plus `day_start_ms` and the scan facts.

use axum::extract::Query;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use summrise_control::ApiError;

use super::ReadState;
use crate::entry::audit_log::sentence::line_sentence;
use crate::entry::audit_log::{AuditLog, DAY_SCAN_LIMIT};
use crate::entry::door::DoorState;

/// How many lines `/audit` returns when the caller names no limit.
const DEFAULT_LOG_LIMIT: usize = 100;

/// The largest limit the log routes honor: an operator reading an index must not pull an
/// unbounded slice of it.
const MAX_LOG_LIMIT: usize = 1000;

/// The `?limit=&device=&from=&to=` shape `/audit` reads.
#[derive(Deserialize)]
struct AuditQuery {
    limit: Option<String>,
    device: Option<String>,
    from: Option<String>,
    to: Option<String>,
}

/// The `?device=` shape `/audit/day` reads.
#[derive(Deserialize)]
struct AuditDayQuery {
    device: Option<String>,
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

/// A range's answer: the lines and the facts the page needs to state the bounds it drew.
#[derive(serde::Serialize)]
struct AuditRangeView {
    lines: Vec<Value>,
    /// How many lines the backwards scan examined (the cost, not a count of matches).
    lines_read: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    since_ms: Option<u64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    bounded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    scan_limit: Option<usize>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    at_limit: bool,
}

/// One day as `/audit/day` serves it: the same numbers the hub's sentence and the page's header
/// read, so two surfaces of one day cannot count two different sets of lines.
#[derive(serde::Serialize)]
struct DaySummary {
    client_calls: u64,
    failed: u64,
    console: u64,
    console_failed: u64,
    poll: u64,
    poll_failed: u64,
    unattributed: u64,
    unattributed_failed: u64,
    day_start_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    since_ms: Option<u64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    bounded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    scan_limit: Option<usize>,
    lines_read: usize,
}

/// The opened hub audit index, or the closed 503 when this door has none (direct fixtures only).
#[allow(clippy::result_large_err)] // the closed error answer is the wire Response every door returns
fn index(state: &DoorState) -> Result<&AuditLog, Response> {
    state.audit_index.as_deref().ok_or_else(super::unavailable)
}

/// Parse the `?limit=` both log routes read: missing means 100; any parse failure is
/// `invalid_limit`; a value above 1000 is clamped.
fn log_limit(limit: Option<&str>) -> Result<usize, ApiError> {
    let limit = match limit {
        None => DEFAULT_LOG_LIMIT,
        Some(text) => text
            .parse::<usize>()
            .map_err(|_| ApiError::bad_request("invalid_limit"))?,
    };
    Ok(limit.min(MAX_LOG_LIMIT))
}

/// Parse the range pair. Both absent is the newest window; anything else must name two moments
/// with the second later than the first.
fn audit_window(from: Option<&str>, to: Option<&str>) -> Result<AuditWindow, ApiError> {
    let invalid = || ApiError::bad_request("invalid_range");
    match (from, to) {
        (None, None) => Ok(AuditWindow::Newest),
        (Some(from), Some(to)) => {
            let from_ms = from.parse::<u64>().map_err(|_| invalid())?;
            let to_ms = to.parse::<u64>().map_err(|_| invalid())?;
            if from_ms >= to_ms {
                return Err(invalid());
            }
            Ok(AuditWindow::Range { from_ms, to_ms })
        }
        _ => Err(invalid()),
    }
}

/// Attach the stored `sentence` to each line, the same sentence the live stream carries.
fn with_sentences(lines: Vec<Value>) -> Vec<Value> {
    lines
        .into_iter()
        .map(|mut line| {
            let sentence = line_sentence(&line);
            line["sentence"] = json!(sentence);
            line
        })
        .collect()
}

/// `GET /audit`: the operator's own rows, newest first, one JSON line each.
pub(crate) fn list(
    state: &DoorState,
    _reads: &ReadState,
    uri: &axum::http::Uri,
    _now_ms: u64,
) -> Response {
    let audit = match index(state) {
        Ok(audit) => audit,
        Err(response) => return response,
    };
    let query: AuditQuery = match Query::<AuditQuery>::try_from_uri(uri) {
        Ok(Query(query)) => query,
        Err(_) => {
            return ApiError::bad_request("invalid_query")
                .saying("the query string is not one this route reads")
                .into_response();
        }
    };
    let limit = match log_limit(query.limit.as_deref()) {
        Ok(limit) => limit,
        Err(error) => return error.into_response(),
    };
    let window = match audit_window(query.from.as_deref(), query.to.as_deref()) {
        Ok(window) => window,
        Err(error) => return error.into_response(),
    };
    match window {
        AuditWindow::Newest => {
            let lines = match query.device.as_deref() {
                Some(device) => audit.newest_for(device, limit),
                None => audit.newest(limit),
            };
            Json(with_sentences(lines)).into_response()
        }
        AuditWindow::Range { from_ms, to_ms } => {
            let read = audit.range(from_ms, to_ms);
            let mut lines: Vec<Value> = read
                .lines
                .into_iter()
                .filter(|line| match query.device.as_deref() {
                    Some(device) => line.get("device_id").and_then(Value::as_str) == Some(device),
                    None => true,
                })
                .collect();
            let at_limit = lines.len() > limit;
            lines.truncate(limit);
            Json(AuditRangeView {
                lines: with_sentences(lines),
                lines_read: read.lines_read,
                since_ms: read.since_ms,
                bounded: read.bounded,
                scan_limit: read.bounded.then_some(DAY_SCAN_LIMIT),
                at_limit,
            })
            .into_response()
        }
    }
}

/// `GET /audit/source`: the file the index reads, its size and the moments its lines span.
pub(crate) fn source(state: &DoorState, _reads: &ReadState) -> Response {
    match index(state) {
        Ok(audit) => Json(audit.source()).into_response(),
        Err(response) => response,
    }
}

/// `GET /audit/day?device=`: the local calendar day counted from the index.
pub(crate) fn day(
    state: &DoorState,
    _reads: &ReadState,
    uri: &axum::http::Uri,
    now_ms: u64,
) -> Response {
    let audit = match index(state) {
        Ok(audit) => audit,
        Err(response) => return response,
    };
    let query: AuditDayQuery = match Query::<AuditDayQuery>::try_from_uri(uri) {
        Ok(Query(query)) => query,
        Err(_) => {
            return ApiError::bad_request("invalid_query")
                .saying("the query string is not one this route reads")
                .into_response();
        }
    };
    let read = audit.day(now_ms);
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
        scan_limit: read.bounded.then_some(DAY_SCAN_LIMIT),
        lines_read: read.lines_read,
    })
    .into_response()
}

/// `GET /audit/export?from=&to=&device=`: one answered range as a JSON Lines download.
pub(crate) fn export(
    state: &DoorState,
    _reads: &ReadState,
    uri: &axum::http::Uri,
    _now_ms: u64,
) -> Response {
    let audit = match index(state) {
        Ok(audit) => audit,
        Err(response) => return response,
    };
    let query: AuditQuery = match Query::<AuditQuery>::try_from_uri(uri) {
        Ok(Query(query)) => query,
        Err(_) => {
            return ApiError::bad_request("invalid_query")
                .saying("the query string is not one this route reads")
                .into_response();
        }
    };
    let (from_ms, to_ms) = match audit_window(query.from.as_deref(), query.to.as_deref()) {
        Ok(AuditWindow::Range { from_ms, to_ms }) => (from_ms, to_ms),
        Ok(AuditWindow::Newest) => {
            return ApiError::bad_request("invalid_range").into_response();
        }
        Err(error) => return error.into_response(),
    };
    let from = match export_instant(from_ms) {
        Ok(from) => from,
        Err(error) => return error.into_response(),
    };
    let to = match export_instant(to_ms) {
        Ok(to) => to,
        Err(error) => return error.into_response(),
    };
    let read = audit.range(from_ms, to_ms);
    let range_header = format!("from={from_ms}; to={to_ms}");
    if read.bounded {
        let message = format!(
            "the range needs more than the {}-line scan bound; ask for a narrower range",
            thousands(DAY_SCAN_LIMIT)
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
            &DAY_SCAN_LIMIT.to_string(),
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
    // The scan reads backwards; the file is chronological, without re-sorting equal moments.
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
fn export_instant(ms: u64) -> Result<chrono::DateTime<chrono::Utc>, ApiError> {
    use chrono::{TimeZone, Utc};

    let ms = i64::try_from(ms).map_err(|_| ApiError::bad_request("invalid_range"))?;
    Utc.timestamp_millis_opt(ms)
        .single()
        .ok_or_else(|| ApiError::bad_request("invalid_range"))
}

/// The download's filename: `summrise-audit-<from>_to_<to>[_<device short>].ndjson`.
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
/// canonical id's alphabet. A caller string outside that alphabet is not put in a filename.
fn export_device_short(device: &str) -> Option<String> {
    let short: String = device.chars().take(12).collect();
    (!short.is_empty()
        && short
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-'))
    .then_some(short)
}

/// Put one ASCII header on a response.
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

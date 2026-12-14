//! Building the `entry.request.v1` body of the terminal stream call, and reading its cursor.
//!
//! Extracted from `terminal.rs`. The handler imports the two it calls, and the tests reach
//! `cursor_from` and `stream_request_body` through the parent, so the paths stay the same.

use super::*;

/// The `cursor` member of the stream call, or why the request cannot name one.
///
/// `?from=N` (U-C36-5 B) is the explicit query form and wins when present; a value that is not a
/// `u64` is refused rather than dropped. Otherwise the `Last-Event-ID` text goes through
/// [`upstream_cursor`] verbatim and is kept only when it is a `u64` - the protocol's cursor type -
/// so a string is never smuggled into the field.
pub(super) fn cursor_from(headers: &HeaderMap, query: Option<&str>) -> Result<Option<u64>, ()> {
    if let Some(from) = query_parameter(query, "from") {
        return from.parse::<u64>().map(Some).map_err(|_| ());
    }
    let last_event_id = headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok());
    Ok(upstream_cursor(last_event_id).and_then(|text| text.parse::<u64>().ok()))
}

/// One query parameter's raw value (no percent decoding: a cursor is digits).
pub(super) fn query_parameter<'a>(query: Option<&'a str>, name: &str) -> Option<&'a str> {
    query?.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (key == name).then_some(value)
    })
}

/// The inner `entry.request.v1` body of the one stream call this handler opens.
///
/// Same ten fields (plus `cursor`) the one-shot relay builds from the browser request: the
/// cookies and the host are stripped, the assertion travels as the decoded envelope text, and
/// nothing here reads the request path into an answer.
pub(super) fn stream_request_body(
    state: &DoorState,
    headers: &HeaderMap,
    path: &str,
    query: Option<String>,
    assertion: String,
    cursor: Option<u64>,
) -> Value {
    let mut inner_headers = Map::new();
    for (name, value) in headers.iter() {
        let name = name.as_str();
        if request_header_stripped(name) {
            continue;
        }
        let Ok(text) = value.to_str() else {
            continue;
        };
        match inner_headers.get_mut(name) {
            Some(Value::String(existing)) => {
                existing.push_str(", ");
                existing.push_str(text);
            }
            _ => {
                inner_headers.insert(name.to_owned(), Value::String(text.to_owned()));
            }
        }
    }
    let mut inner = json!({
        "schema": "entry.request.v1",
        "method": "GET",
        "route": "terminal.stream",
        "path": path,
        "query": query,
        "headers": Value::Object(inner_headers),
        "body_b64": Value::Null,
        "assertion": assertion,
        "entry_device": state.identity.public_hex(),
        "request_id": random_hex(16),
    });
    if let Some(cursor) = cursor {
        inner["cursor"] = json!(cursor);
    }
    inner
}

/// Whether one browser header is stripped before the inner body (the proxy's Q4 set).
///
/// Restated here for the same reason as [`auth_refusal`]: the predicate lives in a file outside
/// this slice's write scope.
pub(super) fn request_header_stripped(name: &str) -> bool {
    matches!(name, "authorization" | "cookie" | "host" | "content-length")
        || name.starts_with("x-forwarded-")
}

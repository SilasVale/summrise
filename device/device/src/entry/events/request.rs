//! The upstream request the events feed opens: its body, and which request headers are
//! stripped before it travels.
//!
//! Split from `entry/events.rs` (third cut). `super::*` brings the parent imports.

use super::*;

/// The inner `entry.request.v1` body of the one stream call this handler opens.
///
/// Same ten fields (plus `cursor`) the one-shot relay builds from the browser request: the
/// cookies and the host are stripped, the assertion travels as the decoded envelope text, and
/// nothing here reads the request path into an answer.
pub(crate) fn stream_request_body(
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
        "route": "events.stream",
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
pub(crate) fn request_header_stripped(name: &str) -> bool {
    matches!(name, "authorization" | "cookie" | "host" | "content-length")
        || name.starts_with("x-forwarded-")
}

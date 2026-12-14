//! The upstream opening helpers: the closed refusals for a stream that cannot open and
//! the inner `entry.request.v1` body the handler sends.

use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::Response;
use serde_json::{json, Map, Value};

use crate::entry::auth::random_hex;
use crate::entry::door::{entry_error, DoorState};
use crate::entry::routes::RouteId;
use crate::entry::upstream::UpstreamError;

/// The ruled capacity refusal (U-C36-13 A): 503, `Retry-After: 2`, the closed error body.
pub(crate) fn capacity_refusal(route: RouteId) -> Response {
    let mut response = entry_error(
        StatusCode::SERVICE_UNAVAILABLE,
        "entry_stream_limit",
        Some(route),
    );
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("2"));
    response
}

/// The closed answer for a failed upstream open, before the socket is upgraded.
pub(crate) fn upstream_refusal(error: &UpstreamError, route: RouteId) -> Response {
    match error {
        UpstreamError::Unavailable => entry_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "entry_upstream_unavailable",
            Some(route),
        ),
        UpstreamError::Timeout => entry_error(
            StatusCode::GATEWAY_TIMEOUT,
            "entry_upstream_timeout",
            Some(route),
        ),
        UpstreamError::Refused(_) => entry_error(
            StatusCode::BAD_GATEWAY,
            "entry_upstream_refused",
            Some(route),
        ),
        UpstreamError::Malformed => entry_error(
            StatusCode::BAD_GATEWAY,
            "entry_upstream_malformed",
            Some(route),
        ),
    }
}

/// The inner `entry.request.v1` body of the one stream call this handler opens.
///
/// Same ten fields (no cursor: a live WS has no reconnect offset) the one-shot relay builds from
/// the browser request: the cookies and the host are stripped, the assertion travels as the
/// decoded envelope text, and nothing here reads the request path into an answer.
pub(crate) fn stream_request_body(
    state: &DoorState,
    headers: &HeaderMap,
    path: &str,
    query: Option<String>,
    assertion: String,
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
    json!({
        "schema": "entry.request.v1",
        "method": "GET",
        "route": "ops.frames",
        "path": path,
        "query": query,
        "headers": Value::Object(inner_headers),
        "body_b64": Value::Null,
        "assertion": assertion,
        "entry_device": state.identity.public_hex(),
        "request_id": random_hex(16),
    })
}

/// Whether one browser header is stripped before the inner body (the proxy's Q4 set).
fn request_header_stripped(name: &str) -> bool {
    matches!(name, "authorization" | "cookie" | "host" | "content-length")
        || name.starts_with("x-forwarded-")
}

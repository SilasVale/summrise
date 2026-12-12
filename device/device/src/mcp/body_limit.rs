//! The `/mcp` request body limit: the declared-length check and the collecting cap.
//!
//! Extracted from `mcp.rs` (seam group G10). The router mounts [`limit_request_body`] as a
//! middleware, and the parent re-exports it and [`MAX_BODY_BYTES`], so every `crate::mcp::…`
//! caller path is unchanged.

use axum::body::{Body, Bytes};
use axum::http::{header, Request, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

/// The largest request body `/mcp` accepts, before rmcp parses any JSON.
///
/// 8 MiB leaves room for JSON escaping: a 1 MiB text can serialize to ~6 MiB, so every payload the
/// per-tool caps admit fits. A 10 GB `Content-Length` is refused from the header, and an oversized
/// chunked body fails while it is collected; neither reaches serde or a capability.
pub(crate) const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

pub(crate) async fn limit_request_body(request: Request<Body>, next: Next) -> Response {
    if let Some(declared) = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
    {
        if declared > MAX_BODY_BYTES as u64 {
            return payload_too_large(declared);
        }
    }

    let (parts, body) = request.into_parts();
    let bytes: Bytes = match axum::body::to_bytes(body, MAX_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => return payload_too_large(0),
    };
    next.run(Request::from_parts(parts, Body::from(bytes)))
        .await
}

fn payload_too_large(declared: u64) -> Response {
    let detail = if declared > 0 {
        format!("the request body is {declared} bytes; the MCP limit is {MAX_BODY_BYTES}")
    } else {
        format!("the request body exceeds the MCP limit of {MAX_BODY_BYTES} bytes")
    };
    (StatusCode::PAYLOAD_TOO_LARGE, detail).into_response()
}

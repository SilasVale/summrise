//! The closed answers the terminal stream handler returns: auth, capacity and upstream refusals.
//!
//! Extracted from `terminal.rs`. The parent imports all three for the handler, and the tests
//! reach `upstream_refusal` through it, so the paths stay the same.

use super::*;

/// The closed answer for an auth refusal, in the door's error shape with its route.
///
/// The same mapping the one-shot relay in [`super::proxy`] applies; that helper is private to a
/// file this slice must not edit, so the small match is restated here rather than moved.
pub(super) fn auth_refusal(error: &AuthError, route: RouteId) -> Response {
    let status = match error {
        AuthError::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        AuthError::CrossOrigin => StatusCode::FORBIDDEN,
        AuthError::BadRequest => StatusCode::BAD_REQUEST,
        AuthError::UnsupportedMediaType => StatusCode::UNSUPPORTED_MEDIA_TYPE,
        AuthError::Upstream(UpstreamError::Unavailable) => StatusCode::SERVICE_UNAVAILABLE,
        AuthError::Upstream(UpstreamError::Timeout) => StatusCode::GATEWAY_TIMEOUT,
        _ => StatusCode::UNAUTHORIZED,
    };
    entry_error(status, error.code(), Some(route))
}

/// The ruled capacity refusal (U-C36-13 A): 503, `Retry-After: 2`, the closed error body.
///
/// The code is the existing closed `entry_stream_limit` (the stream's own limit code): the ruling
/// pins the status, the header and the `entry_error` shape, and this slice adds no new literal.
pub(super) fn capacity_refusal(route: RouteId) -> Response {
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

/// The closed answer for a failed upstream open, before any SSE byte is written.
pub(super) fn upstream_refusal(error: &UpstreamError, route: RouteId) -> Response {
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

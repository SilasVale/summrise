//! How a refusal is rendered: the auth gate and the per-viewer capacity bound, each as the
//! entry error the page already reads.
//!
//! Split from `entry/events.rs` (first cut). `super::*` brings the parent imports.

use axum::http::{header, HeaderValue, StatusCode};
use axum::response::Response;

use crate::entry::auth::AuthError;
use crate::entry::door::entry_error;
use crate::entry::routes::RouteId;

/// The closed answer for an auth refusal, in the door's error shape with its route.
///
/// The same mapping the one-shot relay applies; the small match is restated here rather than
/// reaching into another module's private helper.
pub(crate) fn auth_refusal(error: &AuthError, route: RouteId) -> Response {
    let status = match error {
        AuthError::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        AuthError::CrossOrigin => StatusCode::FORBIDDEN,
        AuthError::BadRequest => StatusCode::BAD_REQUEST,
        AuthError::UnsupportedMediaType => StatusCode::UNSUPPORTED_MEDIA_TYPE,
        _ => StatusCode::UNAUTHORIZED,
    };
    entry_error(status, error.code(), Some(route))
}

/// The ruled capacity refusal (U-C36-13 A): 503, `Retry-After: 2`, the closed error body.
///
/// The code is the existing closed `entry_stream_limit` (the stream's own limit code): the ruling
/// pins the status, the header and the `entry_error` shape, and this slice adds no new literal.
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

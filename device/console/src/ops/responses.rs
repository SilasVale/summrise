//! The named refusals every `/ops/*` route answers with: one JSON shape per error code.
//!
//! Explicit refusals are built in [`super::capability::Refusal`] so the code and status stay
//! together; these are the plain helpers for the cases that carry no route-specific detail.

use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use super::OPS_FLAG;

/// Explicit refusals are built in [`super::capability::Refusal`] so the code and status stay together.
pub(crate) fn not_implemented(route: &'static str) -> Response {
    (
        axum::http::StatusCode::NOT_IMPLEMENTED,
        Json(json!({
            "error": "not_implemented",
            "route": route,
            "note": "registered in M0; implemented by the owning later stage"
        })),
    )
        .into_response()
}

pub(crate) fn ops_disabled() -> Response {
    (
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({
            "error": "ops_disabled",
            "flag": OPS_FLAG,
            "note": "legacy SSE /events and 1.5s polls are unchanged"
        })),
    )
        .into_response()
}

/// The answer for a query string that does not deserialize: a named JSON 400, never axum's
/// plain-text extractor rejection. The parameter shape is the route's contract, so a malformed
/// value is refused like `invalid_range` rather than leaking a serde detail to the client.
pub(crate) fn invalid_query() -> Response {
    (
        axum::http::StatusCode::BAD_REQUEST,
        Json(json!({ "error": "invalid_query" })),
    )
        .into_response()
}

/// The answer for a request body that is present but does not deserialize: the body twin of
/// [`invalid_query`], and the same named 400. An absent body is not this error; each route decides
/// whether no body is legal.
pub(crate) fn invalid_body() -> Response {
    (
        axum::http::StatusCode::BAD_REQUEST,
        Json(json!({ "error": "invalid_body" })),
    )
        .into_response()
}

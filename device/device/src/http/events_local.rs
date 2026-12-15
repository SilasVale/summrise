//! `GET /events` on the local entry: this device's own journal only, self scope.
//!
//! The same console-free engine the hub entry mounts, with the local entry's fleet: no cookie,
//! no sign-in, no panel token and no fleet — the local gate (loopback peer, loopback Host,
//! same-origin on state-changing methods) is the proof, and the viewer's feed follows only the
//! local journal. The route is mounted among the local browser routes (`http/router.rs`), so the
//! local gate layers cover it; this module only builds the self-only fleet from the boot's
//! journal and answers the closed refusals in the local entry's own JSON shape.

use super::*;

use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Request, StatusCode};
use axum::response::Response;

use crate::entry::events::fleet::EventViewer;
use crate::entry::events::hub::local_fleet;
use crate::entry::events::{self, EventsRefusal, FleetCursor};
use crate::entry::stream::ViewerCaps;

/// `GET /events` on the local entry: the device's own journal, self scope, no credential.
pub(super) async fn events_local_stream(
    State(app): State<AppState>,
    request: Request<Body>,
    caps: Arc<ViewerCaps>,
) -> Response {
    let headers = request.headers().clone();
    // The local entry requires the local journal: without one the feed cannot exist, and the
    // answer is the closed 503 before any SSE byte (never a console fallback).
    let Some(bus) = app.bus.clone() else {
        return closed_unavailable();
    };
    let self_device = match crate::identity::load_or_mint(&app.data) {
        Ok(identity) => identity.public_hex(),
        Err(_) => return closed_unavailable(),
    };
    let cursor = FleetCursor::from_last_event_id(
        headers
            .get("last-event-id")
            .and_then(|value| value.to_str().ok()),
    );
    let fleet = local_fleet(bus, self_device);
    match events::serve_viewer(fleet, EventViewer::local(), cursor, &caps) {
        Ok(response) => response,
        Err(EventsRefusal::Capacity) => local_capacity_refusal(),
    }
}

/// The closed local refusal for a missing journal: 503, no state change, no retry hint.
fn closed_unavailable() -> Response {
    let mut response = error_response(
        StatusCode::SERVICE_UNAVAILABLE,
        "entry_upstream_unavailable",
        None,
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The local entry's per-viewer capacity refusal: 503 `entry_stream_limit` + `Retry-After: 2`,
/// the same ruled answer the hub entry's capacity refusal gives before any follow opens.
fn local_capacity_refusal() -> Response {
    let mut response = error_response(StatusCode::SERVICE_UNAVAILABLE, "entry_stream_limit", None);
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("2"));
    response
}

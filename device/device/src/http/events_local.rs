//! `GET /events` on the local entry: this device's own journal only, self scope.
//!
//! The same console-free engine the hub entry mounts, with the local entry's fleet: no cookie,
//! no sign-in, no panel token and no fleet — the local gate (loopback peer, loopback Host,
//! same-origin on state-changing methods) is the proof, and the viewer's feed follows only the
//! local journal. The route is mounted among the local browser routes (`http/router.rs`), so the
//! local gate layers cover it; this module only builds the self-only fleet from the boot's
//! journal and answers the closed refusals in the local entry's own JSON shape.

use super::*;

use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use axum::body::Body;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderValue, Request, StatusCode};
use axum::response::Response;
use futures_util::Stream;

use crate::entry::events::fleet::EventViewer;
use crate::entry::events::hub::local_fleet;
use crate::entry::events::{self, EventsRefusal, FleetCursor};
use crate::entry::stream::ViewerCaps;

/// The `/events` SSE body with this connection's page-presence lease attached. The guard is held
/// for the lifetime of the response body: when the client disconnects (or the stream ends) the
/// stream is dropped, the lease drops, and the last approval-capable viewer closing cancels
/// pending approvals as `page_closed`. Presence is derived from these live connections; there is
/// no heartbeat route.
struct PresenceStream {
    inner: axum::body::BodyDataStream,
    _guard: Option<crate::operator::presence::PageViewerGuard>,
}

impl Stream for PresenceStream {
    type Item = Result<Bytes, axum::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.inner).poll_next(cx)
    }
}

/// Whether a `/events` viewer can decide approvals. `approval_ui=0` marks the 2.2.14+ read-only
/// workbench (no approval card). An absent parameter or `approval_ui=1` stays approval-capable so
/// an old page, an API-driven operator or a test keeps the pending/allow/deny flow.
fn viewer_approval_capable(query: Option<&str>) -> bool {
    let Some(query) = query else {
        return true;
    };
    !query
        .split('&')
        .any(|pair| matches!(pair.split_once('='), Some(("approval_ui", "0"))))
}

/// `GET /events` on the local entry: the device's own journal, self scope, no credential.
///
/// `?approval_ui=0` records this connection as a no-approval viewer (the read-only workbench);
/// without it the viewer stays approval-capable (legacy page, API-driven operator, tests).
pub(super) async fn events_local_stream(
    State(app): State<AppState>,
    request: Request<Body>,
    caps: Arc<ViewerCaps>,
) -> Response {
    let headers = request.headers().clone();
    let approval_capable = viewer_approval_capable(request.uri().query());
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
        Ok(mut response) => {
            // One active local `/events` connection is one page viewer. The lease lives exactly
            // as long as the response body, so a page closes → the last approval-capable lease
            // drops → pending approvals cancel (`page_closed`) and new approval-requiring calls
            // answer `approval_unavailable` until an approval-capable page reconnects. A
            // `approval_ui=0` workbench viewer counts as present but never as approval-capable.
            let guard = app.server.operator().enter_page_viewer_with(
                app.audit.clone(),
                app.bus.clone(),
                approval_capable,
            );
            let body = std::mem::take(response.body_mut());
            let stream = PresenceStream {
                inner: body.into_data_stream(),
                _guard: Some(guard),
            };
            *response.body_mut() = Body::from_stream(stream);
            response
        }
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

#[cfg(test)]
mod tests {
    use super::viewer_approval_capable;

    #[test]
    fn only_approval_ui_zero_declares_a_no_approval_viewer() {
        // Legacy / API callers omit the flag and keep the pending/allow/deny flow.
        assert!(viewer_approval_capable(None));
        assert!(viewer_approval_capable(Some("")));
        assert!(viewer_approval_capable(Some("approval_ui=1")));
        assert!(viewer_approval_capable(Some("other=1&approval_ui=1")));
        // The 2.2.14+ read-only workbench declares it has no approval card.
        assert!(!viewer_approval_capable(Some("approval_ui=0")));
        assert!(!viewer_approval_capable(Some("other=1&approval_ui=0")));
        assert!(!viewer_approval_capable(Some("approval_ui=0&other=1")));
        // An explicit 0 anywhere is conservative: never claim a capability the client denied.
        assert!(!viewer_approval_capable(Some(
            "approval_ui=0&approval_ui=1"
        )));
        // Unknown values keep the legacy behaviour (approval-capable).
        assert!(viewer_approval_capable(Some("approval_ui=maybe")));
        assert!(viewer_approval_capable(Some("approval_ui")));
    }
}

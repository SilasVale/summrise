//! S3b: `GET /events` as the page's preserved server-sent events, per viewer and console-free.
//!
//! The handler is the cookie gate (one verify at open, no re-verify per frame), then the viewer's
//! own feed: the hub's own journal followed in-process plus one `events.follow` per online node,
//! merged into the page's existing event names. There is no console link, no console process and
//! no shared upstream feed: every viewer connection owns its cursor, tail/replay, snapshot and
//! node follows, and the process-wide viewer cap bounds tabs to 16.
//!
//! The wire is the page's preserved vocabulary (`snapshot`, `device`, `reset`, `lagged`): the
//! snapshot is `{"lines":[],"running":[]}` (no id), each `device` frame carries the journal
//! envelope verbatim inside `device_event`, each `reset` names the lost range, and each `device`
//! and `reset` carries `id: ev1.<per-device cursor map>`. `activity`, `started`, `finished`,
//! `fleet` and `token` are no longer emitted; the page simply never receives them. `?from=` is
//! dropped: only `Last-Event-ID` (the composite map, or the console's `device:<d>:<seq>`) names
//! a cursor.
//!
//! The local entry mounts the same engine with only its own journal (`http/events_local.rs`),
//! behind the local gate and with no sign-in at all.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::{Request, StatusCode};
use axum::response::Response;

use super::auth::{assertion_text, CookieJar};
use super::door::{c36_route_id, entry_error, DoorState};
use super::stream::{fanout, Feed, RelayLimits, ViewerCaps};

pub(crate) mod cursor;
pub(crate) use cursor::FleetCursor;

pub(crate) mod dial;
pub(crate) mod fleet;
pub(crate) use fleet::{EventFleet, EventViewer};

pub(crate) mod frames;
pub(crate) mod hub;

mod refusals;
pub(crate) use refusals::*;

pub(crate) mod wire;

/// Why one viewer connection was not opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EventsRefusal {
    /// The process-wide viewer cap (16 tabs) is full: the caller answers the closed capacity
    /// refusal with `Retry-After: 2`, before any follow opens.
    Capacity,
}

/// Serve one viewer's merged `/events` feed on an already-verified connection.
///
/// Acquires one process-wide viewer slot (the entry's [`ViewerCaps`], shared with the terminal
/// streams), creates this viewer's own feed, spawns the coordinator behind it and returns the SSE
/// response. The feed is not shared: closing this viewer ends its follows and releases the slot.
pub(crate) fn serve_viewer(
    fleet: Arc<dyn EventFleet>,
    viewer: EventViewer,
    cursor: FleetCursor,
    caps: &Arc<ViewerCaps>,
) -> Result<Response, EventsRefusal> {
    let limits = RelayLimits::default();
    let feed = Feed::new(limits);
    let Some(viewer_handle) = feed.subscribe(caps) else {
        return Err(EventsRefusal::Capacity);
    };
    let source = fleet::spawn_source(fleet, viewer, cursor);
    let relay_feed = Arc::clone(&feed);
    tokio::spawn(async move {
        let mut source = source;
        fanout(&relay_feed, &mut source).await;
    });
    Ok(frames::sse_response(viewer_handle))
}

/// `GET /events` on the hub entry: verify the browser assertion once at open and serve the
/// per-viewer merged feed.
pub(crate) async fn events_stream_handler(
    State(state): State<DoorState>,
    request: Request<Body>,
) -> Response {
    let route = c36_route_id("events.stream");
    // C3-2's door has no authentication to verify against: the channel is unconfigured, which is
    // the same closed 501 the unmounted row answered (N5's placeholder semantics).
    let Some(auth) = state.auth.clone() else {
        return entry_error(StatusCode::NOT_IMPLEMENTED, "entry_not_routed", Some(route));
    };
    let method = request.method().as_str().to_owned();
    let uri = request.uri().clone();
    let path = uri.path().to_owned();
    let headers = request.headers().clone();

    // Cookie gate first: an absent or bad assertion is the closed auth refusal, never a 501.
    let jar = CookieJar::from_headers(&headers);
    let Some(cookie) = jar.assertion.clone() else {
        return entry_error(StatusCode::UNAUTHORIZED, "entry_auth_required", Some(route));
    };
    // One verify at open (U-C36-12); a long stream is not re-verified per frame, and a GET has no
    // body to bind.
    let verified = match auth.verify(&cookie, &method, &path, None) {
        Ok(verified) => verified,
        Err(error) => return auth_refusal(&error, route),
    };
    let assertion = match assertion_text(&cookie) {
        Ok(text) => text,
        Err(error) => return auth_refusal(&error, route),
    };

    // Reconnect cursor: the composite per-device map the page echoes from the last `id:` it saw
    // (or the console-era `device:<d>:<seq>`). `?from=` is dropped.
    let cursor = FleetCursor::from_last_event_id(
        headers
            .get("last-event-id")
            .and_then(|value| value.to_str().ok()),
    );

    // No fleet source wired (no local journal): closed 503 before any SSE byte, never a console
    // fallback.
    let Some(fleet) = state.events.clone() else {
        return entry_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "entry_upstream_unavailable",
            Some(route),
        );
    };
    let viewer = EventViewer::hub(assertion, verified.workspace, verified.role);
    match serve_viewer(fleet, viewer, cursor, &state.viewer_caps) {
        Ok(response) => response,
        Err(EventsRefusal::Capacity) => capacity_refusal(route),
    }
}

#[cfg(test)]
mod tests;

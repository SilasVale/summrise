//! The `/ops/frames` upgrade handler: the Origin and assertion gates, the one shared
//! feed, the opener's upstream stream and the viewer handoff.

use std::sync::Arc;
use std::time::Instant;

use axum::extract::ws::WebSocketUpgrade;
use axum::extract::State;
use axum::http::{header, Request, StatusCode};
use axum::response::Response;
use summrise_protocol::{EntryCall, ENTRY_OP_STREAM_REQUEST};

use super::{capacity_refusal, serve_viewer, stream_request_body, upstream_refusal};
use crate::console_entry::stream_open;
use crate::entry::auth::{assertion_text, CookieJar, WsGate};
use crate::entry::door::{c36_route_id, entry_error, DoorState, FeedKey};
use crate::entry::stream::{fanout, RelayLimits};
use crate::entry::ws::{origin_allowed, upgrade_allowed, SwitchLimiter};

/// The literal path this route's assertion is bound to: the matrix row, never a template
/// (U-C36-7).
const FRAMES_PATH: &str = "/ops/frames";

/// `GET /ops/frames`: gate the upgrade, admit one viewer, then relay both directions.
pub(crate) async fn ops_frames_ws(
    State(state): State<DoorState>,
    upgrade: Option<WebSocketUpgrade>,
    request: Request<axum::body::Body>,
) -> Response {
    let route = c36_route_id("ops.frames");
    // A plain GET is not an upgrade attempt: the row answers its closed 501 before any gate, so
    // the unmounted row's answer survives the mount byte for byte.
    let Some(upgrade) = upgrade else {
        return entry_error(StatusCode::NOT_IMPLEMENTED, "entry_not_routed", Some(route));
    };
    // C3-2's door has no authentication to verify against: no gate can be built, and the row
    // keeps the closed 501 (GU-N7-1 A).
    let Some(auth) = state.auth.clone() else {
        return entry_error(StatusCode::NOT_IMPLEMENTED, "entry_not_routed", Some(route));
    };
    let uri = request.uri().clone();
    let headers = request.headers().clone();
    let path = uri.path().to_owned();
    let query = uri.query().map(str::to_owned);

    // A cookie-authenticated upgrade is a cross-site request forgery target by default: the
    // origin must be the door's own https origin (or a same-origin fetch claim when absent).
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok());
    let sec_fetch_site = headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok());
    if !origin_allowed(origin, sec_fetch_site, &state.allowed_hosts) {
        return entry_error(StatusCode::FORBIDDEN, "entry_cross_origin", Some(route));
    }
    // The assertion is verified exactly as a cookie is, bound to the route's literal path.
    let jar = CookieJar::from_headers(&headers);
    let gate = WsGate::new(auth, FRAMES_PATH.to_owned());
    if !upgrade_allowed(true, jar.assertion.as_deref(), &gate) {
        return entry_error(StatusCode::UNAUTHORIZED, "entry_auth_required", Some(route));
    }
    // The gate just verified the assertion; the upstream call carries its decoded envelope text.
    let assertion = match jar.assertion.as_deref().map(assertion_text) {
        Some(Ok(text)) => text,
        // The gate admitted it, so a decode failure here is a shape the verify already refused;
        // answer the same closed auth refusal rather than inventing a second code.
        Some(Err(_)) | None => {
            return entry_error(StatusCode::UNAUTHORIZED, "entry_auth_required", Some(route))
        }
    };

    // One feed per matrix row (this row has no instance parameters): the first viewer opens the
    // one upstream stream, every later viewer only subscribes.
    let key = FeedKey::OpsFrames;
    let limits = RelayLimits::default();
    let (mut feed, mut is_opener) = state.feeds.get_or_create_or_open(key.clone(), limits);
    let viewer = match feed.subscribe(&state.viewer_caps) {
        Some(viewer) => viewer,
        None if feed.is_ended() => {
            // Terminal: the registry may replace it exactly once. The opening flag is the
            // opener's to clear; without that the re-call would hand back the ended feed.
            if is_opener {
                state.feeds.finish_open(&key);
            }
            (feed, is_opener) = state.feeds.get_or_create_or_open(key.clone(), limits);
            match feed.subscribe(&state.viewer_caps) {
                Some(viewer) => viewer,
                None => {
                    if is_opener {
                        state.feeds.finish_open(&key);
                    }
                    return capacity_refusal(route);
                }
            }
        }
        None => {
            // Full (per feed, process-wide, or both) - indistinguishable here, and never a
            // reason to evict: live viewers would be killed. Refuse and let the page retry.
            if is_opener {
                state.feeds.finish_open(&key);
            }
            return capacity_refusal(route);
        }
    };

    let mut up = None;
    if is_opener {
        let inner = stream_request_body(&state, &headers, &path, query, assertion);
        let call = EntryCall::new(ENTRY_OP_STREAM_REQUEST, inner);
        if call.validate().is_err() {
            state.feeds.finish_open(&key);
            state.feeds.evict_if_same(&key, &feed);
            return entry_error(StatusCode::BAD_REQUEST, "bad_request", Some(route));
        }
        match stream_open(call).await {
            Ok(mut source) => {
                // The write half of this same stream: the loop sends the page's controls back
                // on the id the open allocated. A later viewer has none (the source lives with
                // the opener's relay), so it is receive-only.
                up = source.up();
                let relay_feed = Arc::clone(&feed);
                let relay_key = key.clone();
                let registry = Arc::clone(&state.feeds);
                tokio::spawn(async move {
                    fanout(&relay_feed, &mut source).await;
                    // The opener owns the registry row's cleanup, and only after its relay
                    // returns: the ptr-eq guard never removes a feed replaced under the lock.
                    registry.evict_if_same(&relay_key, &relay_feed);
                });
                state.feeds.finish_open(&key);
            }
            Err(error) => {
                state.feeds.finish_open(&key);
                state.feeds.evict_if_same(&key, &feed);
                return upstream_refusal(&error, route);
            }
        }
    }

    upgrade.on_upgrade(move |socket| async move {
        serve_viewer(socket, viewer, up, SwitchLimiter::default(), Instant::now).await;
    })
}

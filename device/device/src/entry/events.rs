//! C3_6 N6: `GET /events` as server-sent events, and [`upstream_cursor`]'s first production caller.
//!
//! The handler is the cookie gate, then the one events feed, then one viewer writing frames as
//! they arrive: the first viewer of a feed opens the one upstream stream and drives it with
//! [`fanout`], every later viewer only subscribes. Upstream chunks are relayed byte for byte -
//! the entry neither parses nor rewrites the page's event shapes (U-C36-6) - and the one frame
//! the entry itself writes for a viewer that fell behind is the `lagged` marker the page already
//! understands (U-C36-11).
//!
//! Cursor: the browser's reconnect cursor reaches the upstream as the stream call's `cursor`,
//! which the protocol accepts only as a `u64` payload byte offset. [`upstream_cursor`] forwards
//! the `Last-Event-ID` text verbatim; a text that is not a `u64` cannot become that cursor and is
//! not copied into it - the header itself still travels upstream unchanged, so the console can
//! apply its own id grammar. The ruled query form `?from=N` (U-C36-5 option B) is read first.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, Request, StatusCode};
use axum::response::Response;
use serde_json::{json, Map, Value};
use summrise_protocol::{EntryCall, ENTRY_OP_STREAM_REQUEST};

use super::auth::{assertion_text, random_hex, AuthError, CookieJar};
use super::door::{c36_route_id, entry_error, DoorState, FeedKey};
use super::routes::RouteId;
use super::stream::{fanout, upstream_cursor, FeedEvent, RelayLimits, StreamEnd, Viewer};
use super::upstream::UpstreamError;
use crate::console_entry::stream_open;

mod refusals;

pub(crate) use refusals::*;

mod cursor;

pub(crate) use cursor::*;

mod request;

pub(crate) use request::*;

mod frames;

pub(crate) use frames::*;

/// A comment frame written when the upstream is quiet, so a proxy does not drop a live stream.
const KEEP_ALIVE: Duration = Duration::from_secs(15);

/// `GET /events`: relay the audit's server-sent events to one browser viewer.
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
    let query = uri.query().map(str::to_owned);
    let headers = request.headers().clone();

    // Cookie gate first: an absent or bad assertion is the closed auth refusal, never a 501.
    let jar = CookieJar::from_headers(&headers);
    let Some(cookie) = jar.assertion.clone() else {
        return entry_error(StatusCode::UNAUTHORIZED, "entry_auth_required", Some(route));
    };
    // One verify at open (U-C36-12); a long stream is not re-verified per frame, and a GET has no
    // body to bind.
    if let Err(error) = auth.verify(&cookie, &method, &path, None) {
        return auth_refusal(&error, route);
    }
    let assertion = match assertion_text(&cookie) {
        Ok(text) => text,
        Err(error) => return auth_refusal(&error, route),
    };

    let cursor = match cursor_from(&headers, query.as_deref()) {
        Ok(cursor) => cursor,
        // A query `from` the caller wrote and the protocol cannot carry is the caller's mistake,
        // answered closed - never silently dropped.
        Err(()) => return entry_error(StatusCode::BAD_REQUEST, "bad_request", Some(route)),
    };
    let inner = stream_request_body(&state, &headers, &path, query, assertion, cursor);
    let call = EntryCall::new(ENTRY_OP_STREAM_REQUEST, inner);
    if call.validate().is_err() {
        return entry_error(StatusCode::BAD_REQUEST, "bad_request", Some(route));
    }

    // The one events feed (U-C36-3 A): a viewer subscribes before any upstream opens, so a
    // just-spawned `fanout` can never see the feed closed with zero viewers.
    let key = FeedKey::Events;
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

    if is_opener {
        match stream_open(call).await {
            Ok(mut source) => {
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

    sse_response(viewer)
}

#[cfg(test)]
mod tests;

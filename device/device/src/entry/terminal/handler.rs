//! `GET /terminal/:device/:session/stream`: the terminal stream handler.
//!
//! Extracted from `terminal.rs`. It is the module's one public entry, re-exported by the
//! parent as `terminal_stream_handler`; `entry/door.rs` mounts it on the route.

use super::*;

/// `GET /terminal/:device/:session/stream`: relay one terminal session to one browser viewer.
pub(crate) async fn terminal_stream_handler(
    State(state): State<DoorState>,
    Path((device, session)): Path<(String, String)>,
    request: Request<Body>,
) -> Response {
    let route = c36_route_id("terminal.stream");
    // Without an auth state there is nothing to verify against: the channel is unconfigured,
    // which is the same closed 501 the unmounted row answered (N5's placeholder semantics).
    let Some(auth) = state.auth.clone() else {
        return entry_error(StatusCode::NOT_IMPLEMENTED, "entry_not_routed", Some(route));
    };
    let method = request.method().as_str().to_owned();
    let uri = request.uri().clone();
    // The assertion binds the concrete instance path, never the matrix template.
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

    // One feed per instance key (U-C36-3 A): a viewer subscribes before any upstream opens, so a
    // just-spawned `fanout` can never see the feed closed with zero viewers.
    let expected_device = device.clone();
    let key = FeedKey::Terminal { device, session };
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
        // The mesh opener, when one is wired, replaces the console link for this
        // route only (C5a-S3); without one the console `stream_open` remains the
        // transition fallback, byte-for-byte the pre-S3 path. Feed, viewer and
        // gate semantics above are identical on both legs.
        if let Some(opener) = state.terminal_streams.as_ref() {
            match opener.open_terminal(call, &expected_device).await {
                Ok(mut source) => {
                    let relay_feed = Arc::clone(&feed);
                    let relay_key = key.clone();
                    let registry = Arc::clone(&state.feeds);
                    tokio::spawn(async move {
                        fanout(&relay_feed, &mut source).await;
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
        } else {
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
    }

    sse_response(viewer)
}

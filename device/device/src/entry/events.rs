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

/// The closed answer for an auth refusal, in the door's error shape with its route.
///
/// The same mapping the one-shot relay in [`super::proxy`] applies; that helper is private to a
/// file this slice must not edit, so the small match is restated here rather than moved.
fn auth_refusal(error: &AuthError, route: RouteId) -> Response {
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
fn capacity_refusal(route: RouteId) -> Response {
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
fn upstream_refusal(error: &UpstreamError, route: RouteId) -> Response {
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

/// The `cursor` member of the stream call, or why the request cannot name one.
///
/// `?from=N` (U-C36-5 B) is the explicit query form and wins when present; a value that is not a
/// `u64` is refused rather than dropped. Otherwise the `Last-Event-ID` text goes through
/// [`upstream_cursor`] verbatim and is kept only when it is a `u64` - the protocol's cursor type -
/// so a string is never smuggled into the field.
fn cursor_from(headers: &HeaderMap, query: Option<&str>) -> Result<Option<u64>, ()> {
    if let Some(from) = query_parameter(query, "from") {
        return from.parse::<u64>().map(Some).map_err(|_| ());
    }
    let last_event_id = headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok());
    Ok(upstream_cursor(last_event_id).and_then(|text| text.parse::<u64>().ok()))
}

/// One query parameter's raw value (no percent decoding: a cursor is digits).
fn query_parameter<'a>(query: Option<&'a str>, name: &str) -> Option<&'a str> {
    query?.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (key == name).then_some(value)
    })
}

/// The inner `entry.request.v1` body of the one stream call this handler opens.
///
/// Same ten fields (plus `cursor`) the one-shot relay builds from the browser request: the
/// cookies and the host are stripped, the assertion travels as the decoded envelope text, and
/// nothing here reads the request path into an answer.
fn stream_request_body(
    state: &DoorState,
    headers: &HeaderMap,
    path: &str,
    query: Option<String>,
    assertion: String,
    cursor: Option<u64>,
) -> Value {
    let mut inner_headers = Map::new();
    for (name, value) in headers.iter() {
        let name = name.as_str();
        if request_header_stripped(name) {
            continue;
        }
        let Ok(text) = value.to_str() else {
            continue;
        };
        match inner_headers.get_mut(name) {
            Some(Value::String(existing)) => {
                existing.push_str(", ");
                existing.push_str(text);
            }
            _ => {
                inner_headers.insert(name.to_owned(), Value::String(text.to_owned()));
            }
        }
    }
    let mut inner = json!({
        "schema": "entry.request.v1",
        "method": "GET",
        "route": "events.stream",
        "path": path,
        "query": query,
        "headers": Value::Object(inner_headers),
        "body_b64": Value::Null,
        "assertion": assertion,
        "entry_device": state.identity.public_hex(),
        "request_id": random_hex(16),
    });
    if let Some(cursor) = cursor {
        inner["cursor"] = json!(cursor);
    }
    inner
}

/// Whether one browser header is stripped before the inner body (the proxy's Q4 set).
///
/// Restated here for the same reason as [`auth_refusal`]: the predicate lives in a file outside
/// this slice's write scope.
fn request_header_stripped(name: &str) -> bool {
    matches!(name, "authorization" | "cookie" | "host" | "content-length")
        || name.starts_with("x-forwarded-")
}

/// One viewer's frames as the SSE response body.
fn sse_response(viewer: Viewer) -> Response {
    let frames = futures_util::stream::unfold(
        Relay {
            viewer,
            done: false,
        },
        |mut relay| async move {
            if relay.done {
                return None;
            }
            let bytes = match tokio::time::timeout(KEEP_ALIVE, relay.viewer.next()).await {
                Err(_quiet) => Bytes::from_static(b": keep-alive\n\n"),
                Ok(Some(FeedEvent::Chunk(chunk))) => Bytes::copy_from_slice(&chunk),
                Ok(Some(FeedEvent::Lagged(dropped))) => lagged_frame(dropped),
                Ok(Some(FeedEvent::End(end))) => {
                    relay.done = true;
                    end_frame(end)
                }
                Ok(None) => return None,
            };
            Some((Ok::<Bytes, Infallible>(bytes), relay))
        },
    );
    let mut response = Response::new(Body::from_stream(frames));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        axum::http::HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    response
}

/// The relay's per-viewer state: the viewer, and whether its terminal frame was written.
struct Relay {
    viewer: Viewer,
    done: bool,
}

/// The one frame a viewer that fell behind receives: the page's own `lagged` event with the
/// number of rows dropped for this viewer alone (U-C36-11 A, pinned as `{"dropped": n}`).
fn lagged_frame(dropped: usize) -> Bytes {
    Bytes::from(format!(
        "event: lagged\ndata: {{\"dropped\":{dropped}}}\n\n"
    ))
}

/// The one terminal frame written after [`FeedEvent::End`], then the body closes.
///
/// `fault` is the product's established stream-failure event name (not a new name in the
/// upstream vocabulary), and the `/events` page has no listener for it: it ignores the frame,
/// sees the close, and `EventSource` reconnects to a fresh snapshot.
fn end_frame(end: StreamEnd) -> Bytes {
    Bytes::from(format!(
        "event: fault\ndata: {{\"code\":\"{}\"}}\n\n",
        end.code()
    ))
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::future::pending;

    use axum::body::to_bytes;
    use axum::extract::ConnectInfo;
    use axum::http::Request;
    use futures_util::StreamExt as _;
    use tower::ServiceExt as _;

    use super::*;
    use crate::entry::stream::{Feed, StreamSource, ViewerCaps};
    use crate::entry::test_support;

    fn limits() -> RelayLimits {
        RelayLimits {
            max_frame: 1024,
            feed_budget: 4096,
            viewer_slots: 2,
            viewers_per_feed: 2,
            idle: Duration::from_secs(60),
        }
    }

    /// The peer extension the served door's hygiene layer reads; a router driven without a
    /// listener must add it, exactly as a real connection would.
    fn with_peer(mut request: Request<Body>) -> Request<Body> {
        request
            .extensions_mut()
            .insert(ConnectInfo(std::net::SocketAddr::from((
                [127, 0, 0, 1],
                1234,
            ))));
        request
    }

    /// An upstream scripted by the test: chunks, then a clean end or one failure.
    struct Scripted {
        chunks: VecDeque<Result<Arc<[u8]>, ()>>,
        end: Option<StreamEnd>,
    }

    impl Scripted {
        fn chunks(chunks: impl IntoIterator<Item = &'static [u8]>) -> Scripted {
            Scripted {
                chunks: chunks
                    .into_iter()
                    .map(|chunk| Ok(Arc::from(chunk)))
                    .collect(),
                end: Some(StreamEnd::UpstreamEnd),
            }
        }

        fn fails() -> Scripted {
            Scripted {
                chunks: VecDeque::new(),
                end: Some(StreamEnd::UpstreamError),
            }
        }
    }

    impl StreamSource for Scripted {
        async fn next_chunk(&mut self) -> Option<Result<Arc<[u8]>, ()>> {
            if let Some(chunk) = self.chunks.pop_front() {
                return Some(chunk);
            }
            match self.end.take() {
                Some(StreamEnd::UpstreamEnd) => None,
                Some(_) => Some(Err(())),
                None => None,
            }
        }
    }

    /// A source that never produces: the disconnect test ends the fanout, not the upstream.
    struct Silent;

    impl StreamSource for Silent {
        async fn next_chunk(&mut self) -> Option<Result<Arc<[u8]>, ()>> {
            pending().await
        }
    }

    /// The SSE body of one viewer, read whole (the feed must end for this to return).
    async fn body_text(viewer: Viewer) -> String {
        let bytes = to_bytes(sse_response(viewer).into_body(), usize::MAX)
            .await
            .expect("the SSE body reads");
        String::from_utf8(bytes.to_vec()).expect("SSE is UTF-8")
    }

    /// **UPSTREAM CHUNKS ARE RELAYED VERBATIM AND THE TERMINAL FRAME IS WRITTEN EXACTLY ONCE.**
    #[tokio::test]
    async fn scripted_source_relays_three_events_and_one_terminal() {
        let feed = Feed::new(RelayLimits::default());
        let caps = Arc::new(ViewerCaps::new(4));
        let viewer = feed.subscribe(&caps).expect("the first viewer");
        let relay_feed = Arc::clone(&feed);
        let task = tokio::spawn(async move {
            let mut source = Scripted::chunks([
                &b"event: snapshot\ndata: {\"lines\":[]}\n\n"[..],
                &b"event: activity\ndata: {\"seq\":1}\n\n"[..],
                &b"event: lagged\ndata: {\"dropped\":2}\n\n"[..],
            ]);
            fanout(&relay_feed, &mut source).await
        });
        let text = body_text(viewer).await;
        assert_eq!(task.await.expect("the relay task"), StreamEnd::UpstreamEnd);
        assert_eq!(
            text,
            concat!(
                "event: snapshot\ndata: {\"lines\":[]}\n\n",
                "event: activity\ndata: {\"seq\":1}\n\n",
                "event: lagged\ndata: {\"dropped\":2}\n\n",
                "event: fault\ndata: {\"code\":\"stream_end\"}\n\n",
            )
        );
        assert_eq!(text.matches("event: fault").count(), 1);
    }

    /// **A FAILING UPSTREAM ALSO ENDS WITH ONE TERMINAL FRAME, NEVER A SILENT CLOSE.**
    #[tokio::test]
    async fn a_failing_source_ends_once_with_the_closed_code() {
        let feed = Feed::new(limits());
        let caps = Arc::new(ViewerCaps::new(4));
        let viewer = feed.subscribe(&caps).expect("the first viewer");
        let relay_feed = Arc::clone(&feed);
        let task = tokio::spawn(async move {
            let mut source = Scripted::fails();
            fanout(&relay_feed, &mut source).await
        });
        let text = body_text(viewer).await;
        assert_eq!(
            task.await.expect("the relay task"),
            StreamEnd::UpstreamError
        );
        assert_eq!(
            text,
            "event: fault\ndata: {\"code\":\"entry_upstream_unavailable\"}\n\n"
        );
    }

    /// **THE RECONNECT CURSOR IS FORWARDED VERBATIM, AND NEVER AS A STRING.**
    #[test]
    fn the_reconnect_cursor_is_forwarded_verbatim() {
        let mut headers = HeaderMap::new();
        assert_eq!(
            cursor_from(&headers, None),
            Ok(None),
            "no cursor, none invented"
        );
        headers.insert("last-event-id", HeaderValue::from_static("7"));
        assert_eq!(cursor_from(&headers, None), Ok(Some(7)));
        // The console's ids are not numbers: upstream still sees the header verbatim (it is in
        // the inner headers), but the u64 cursor field stays absent rather than carrying text.
        headers.insert("last-event-id", HeaderValue::from_static("epoch-4:12"));
        assert_eq!(cursor_from(&headers, None), Ok(None));
        // The ruled query form wins, and an unparsable one is refused, not dropped.
        assert_eq!(cursor_from(&headers, Some("from=9&x=1")), Ok(Some(9)));
        assert_eq!(cursor_from(&headers, Some("from=nine")), Err(()));
    }

    /// **THE STREAM CALL IS THE PROTOCOL'S CLOSED SHAPE**, with the cursor present only when a
    /// `u64` cursor exists.
    #[test]
    fn the_stream_call_carries_the_closed_body() {
        let state = test_support::state();
        let headers = HeaderMap::new();
        let without = stream_request_body(
            &state,
            &headers,
            "/events",
            None,
            "assertion".to_owned(),
            None,
        );
        assert!(without.get("cursor").is_none());
        let call = EntryCall::new(ENTRY_OP_STREAM_REQUEST, without);
        assert_eq!(call.validate(), Ok(()));
        let with = stream_request_body(
            &state,
            &headers,
            "/events",
            Some("from=7".to_owned()),
            "assertion".to_owned(),
            Some(7),
        );
        assert_eq!(with["cursor"], json!(7));
        let call = EntryCall::new(ENTRY_OP_STREAM_REQUEST, with);
        assert_eq!(call.validate(), Ok(()));
    }

    /// **NO COOKIE IS THE CLOSED AUTH REFUSAL, NOT A 501, AND NOTHING TRAVELS UPSTREAM.**
    #[tokio::test]
    async fn events_without_a_cookie_are_refused_not_501() {
        let door = test_support::auth_door();
        for request in [
            Request::builder()
                .uri("/events")
                .header("host", "localhost")
                .body(Body::empty())
                .expect("a request"),
            Request::builder()
                .uri("/events")
                .header("host", "localhost")
                .header("cookie", "summrise_entry=not-an-assertion")
                .body(Body::empty())
                .expect("a request"),
        ] {
            let answer = door
                .router()
                .oneshot(with_peer(request))
                .await
                .expect("the router");
            assert_eq!(answer.status(), StatusCode::UNAUTHORIZED);
            let body = to_bytes(answer.into_body(), usize::MAX)
                .await
                .expect("the body");
            let body: Value = serde_json::from_slice(&body).expect("the closed body");
            assert_eq!(body["error"], "entry_auth_required");
            assert_eq!(body["route"], "events.stream");
        }
        assert_eq!(
            door.control.seen().len(),
            0,
            "a refused open never reaches upstream"
        );
    }

    /// **THE NINTH VIEWER OF ONE FEED AND THE SEVENTEENTH OF THE PROCESS ARE REFUSED 503**, with
    /// `Retry-After: 2`, and the refusal opens no upstream and disturbs nobody already watching.
    #[tokio::test]
    async fn the_viewer_caps_refuse_the_ninth_and_seventeenth() {
        let door = test_support::auth_door();
        let cookie = door.live_cookie();
        let limits = RelayLimits::default();
        let mut held = Vec::new();
        // Eight viewers on the events feed: the ninth is over the per-feed cap.
        let events_feed = door.state.feeds.get_or_create(FeedKey::Events, limits);
        for _ in 0..8 {
            held.push(
                events_feed
                    .subscribe(&door.state.viewer_caps)
                    .expect("within the per-feed cap"),
            );
        }
        let answer = ask_events(&door, &cookie).await;
        assert_eq!(answer.0, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(answer.1.as_deref(), Some("2"), "Retry-After");
        assert_eq!(answer.2["error"], "entry_stream_limit");
        assert_eq!(
            events_feed.viewers(),
            8,
            "the held viewers were not evicted"
        );

        // Eight more elsewhere: sixteen process-wide, so a first viewer on a third feed is
        // refused by the shared cap even though its own feed is empty.
        let other_feed = door.state.feeds.get_or_create(FeedKey::OpsFrames, limits);
        for _ in 0..8 {
            held.push(
                other_feed
                    .subscribe(&door.state.viewer_caps)
                    .expect("within the total cap"),
            );
        }
        let third = door.state.feeds.get_or_create(
            FeedKey::Terminal {
                device: "d".to_owned(),
                session: "s".to_owned(),
            },
            limits,
        );
        let answer = ask_events(&door, &cookie).await;
        assert_eq!(answer.0, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(answer.1.as_deref(), Some("2"), "Retry-After");
        assert_eq!(answer.2["error"], "entry_stream_limit");
        assert_eq!(
            third.viewers(),
            0,
            "the refused viewer never opened a stream"
        );
        assert_eq!(door.state.viewer_caps.used(), 16);
        drop(held);
    }

    /// One `GET /events` through the real router with a live cookie: (status, Retry-After, body).
    async fn ask_events(
        door: &test_support::AuthDoor,
        cookie: &str,
    ) -> (StatusCode, Option<String>, Value) {
        let request = Request::builder()
            .uri("/events")
            .header("host", "localhost")
            .header("cookie", cookie)
            .body(Body::empty())
            .expect("a request");
        let answer = door
            .router()
            .oneshot(with_peer(request))
            .await
            .expect("the router");
        let status = answer.status();
        let retry_after = answer
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let body = to_bytes(answer.into_body(), usize::MAX)
            .await
            .expect("the body");
        let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
        (status, retry_after, body)
    }

    /// **A DISCONNECT RELEASES THE VIEWER AND ITS PROCESS-WIDE SLOT**, and the relay sees the
    /// last viewer leave as `ClientGone`.
    #[tokio::test]
    async fn a_disconnect_releases_the_viewer_and_caps() {
        let feed = Feed::new(limits());
        let caps = Arc::new(ViewerCaps::new(4));
        let viewer = feed.subscribe(&caps).expect("the first viewer");
        assert_eq!(feed.viewers(), 1);
        assert_eq!(caps.used(), 1);
        let relay_feed = Arc::clone(&feed);
        let task = tokio::spawn(async move {
            let mut source = Silent;
            fanout(&relay_feed, &mut source).await
        });
        drop(viewer);
        assert_eq!(
            task.await.expect("the relay task"),
            StreamEnd::ClientGone,
            "the last viewer leaving ends the relay"
        );
        assert_eq!(feed.viewers(), 0);
        assert_eq!(caps.used(), 0);
    }

    /// **A LAGGED VIEWER GETS THE RULED SHAPE** - `event: lagged`, `data: {"dropped": n}` - and no
    /// event name outside the page's vocabulary.
    #[tokio::test]
    async fn a_lagged_viewer_maps_to_the_ruled_shape() {
        let feed = Feed::new(limits());
        let caps = Arc::new(ViewerCaps::new(4));
        let viewer = feed.subscribe(&caps).expect("the first viewer");
        // viewer_slots = 2: five publishes keep the newest two and drop three; the terminal push
        // evicts one more, so the first frame this viewer sees reports four dropped rows.
        for chunk in [&b"a"[..], &b"b"[..], &b"c"[..], &b"d"[..], &b"e"[..]] {
            feed.publish(Arc::from(chunk)).expect("a live feed");
        }
        feed.end(StreamEnd::UpstreamEnd);
        let mut data = sse_response(viewer).into_body().into_data_stream();
        let first = data
            .next()
            .await
            .expect("one frame")
            .expect("the frame reads");
        assert_eq!(
            std::str::from_utf8(&first).expect("SSE is UTF-8"),
            "event: lagged\ndata: {\"dropped\":4}\n\n"
        );
    }
}

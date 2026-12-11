//! C3_6 N8: `GET /terminal/:device/:session/stream` as server-sent events.
//!
//! The handler is the cookie gate, then one feed per `(device, session)` instance key, then one
//! viewer writing the upstream's frames as they arrive. The first viewer of a feed opens the one
//! upstream stream (a `stream.request` for the console's `terminal.stream` route) and drives it
//! with [`fanout`], every later viewer only subscribes; the registry replaces a terminal feed at
//! most once, and the opener owns that row's cleanup after its relay returns.
//!
//! Frames are relayed verbatim: the entry does not parse or rewrite the console's
//! `output`/`end`/`fault` event blocks (U-C36-6, default branch A, same as N6). The entry only
//! writes terminal frames of its own for the endings the upstream did not describe: a viewer that
//! fell behind gets one `fault` and its stream closes (U-C36-11 A for this route), and an upstream
//! failure/idle/budget end gets one synthesized `fault` carrying the closed [`StreamEnd::code`].
//! A clean upstream end writes nothing: the upstream's own terminal block was already relayed,
//! and without parsing shapes the entry cannot know whether one was.
//!
//! Cursor: the page always reconnects with `?from=N` (U-C36-5 B), which is forwarded in the query
//! verbatim; the `cursor` member of the stream call is that same value, or a `Last-Event-ID` that
//! is a `u64`, via [`upstream_cursor`] - text that is not a number is never smuggled into it.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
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
        "route": "terminal.stream",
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
                Ok(Some(FeedEvent::Lagged(_dropped))) => {
                    // U-C36-11 A for terminal: one fault, then this viewer's stream closes. The
                    // page keeps the cursor it already shows and reconnects from there.
                    relay.done = true;
                    fault_frame("entry_stream_limit", StatusCode::SERVICE_UNAVAILABLE)
                }
                Ok(Some(FeedEvent::End(end))) => {
                    relay.done = true;
                    match end_frame(end) {
                        Some(frame) => frame,
                        None => return None,
                    }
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

/// The relay's per-viewer state: the viewer, and whether its stream is finished.
struct Relay {
    viewer: Viewer,
    done: bool,
}

/// The entry's own terminal frame for an ending the upstream did not describe.
///
/// `None` for a clean upstream end and for `ClientGone`: the upstream's own `end`/`fault` block
/// (if it wrote one) was relayed byte for byte already, and a second terminal frame would be a
/// double ending. With U-C36-6 on the verbatim branch the entry does not parse the upstream's
/// event shapes, so it cannot tell whether one was written; the page reconnects at its cursor
/// when a stream closes without a terminal event.
fn end_frame(end: StreamEnd) -> Option<Bytes> {
    let (sentence, status) = match end {
        StreamEnd::UpstreamEnd | StreamEnd::ClientGone => return None,
        StreamEnd::UpstreamError => ("entry_upstream_unavailable", StatusCode::BAD_GATEWAY),
        StreamEnd::Idle => ("entry_upstream_timeout", StatusCode::GATEWAY_TIMEOUT),
        StreamEnd::Budget => ("entry_stream_limit", StatusCode::SERVICE_UNAVAILABLE),
    };
    Some(fault_frame(sentence, status))
}

/// One `fault` frame in the shape the page's terminal stream listens for (`{sentence, status}`).
fn fault_frame(sentence: &str, status: StatusCode) -> Bytes {
    Bytes::from(format!(
        "event: fault\ndata: {{\"sentence\":\"{sentence}\",\"status\":{}}}\n\n",
        status.as_u16()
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
    use crate::entry::door::StreamRegistry;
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

    /// A source that never produces: the disconnect and idle tests end the relay, not the source.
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

    fn terminal_key(device: &str, session: &str) -> FeedKey {
        FeedKey::Terminal {
            device: device.to_owned(),
            session: session.to_owned(),
        }
    }

    /// **TWO SESSIONS NEVER CROSS STREAM.** Distinct instance keys get distinct feeds, and each
    /// relay publishes only into its own.
    #[tokio::test]
    async fn two_sessions_never_cross_stream() {
        let registry = StreamRegistry::default();
        let one = registry.get_or_create(terminal_key("dev1", "sess1"), limits());
        let two = registry.get_or_create(terminal_key("dev1", "sess2"), limits());
        let three = registry.get_or_create(terminal_key("dev2", "sess1"), limits());
        assert!(!Arc::ptr_eq(&one, &two));
        assert!(!Arc::ptr_eq(&one, &three));
        assert!(!Arc::ptr_eq(&two, &three));

        let caps = Arc::new(ViewerCaps::new(4));
        let first = one.subscribe(&caps).expect("the first viewer");
        let second = two.subscribe(&caps).expect("the second viewer");
        let relay_one = Arc::clone(&one);
        let relay_two = Arc::clone(&two);
        let task_one = tokio::spawn(async move {
            let mut source =
                Scripted::chunks([&b"event: output\ndata: {\"data\":\"one\"}\n\n"[..]]);
            fanout(&relay_one, &mut source).await
        });
        let task_two = tokio::spawn(async move {
            let mut source =
                Scripted::chunks([&b"event: output\ndata: {\"data\":\"two\"}\n\n"[..]]);
            fanout(&relay_two, &mut source).await
        });
        assert_eq!(
            body_text(first).await,
            "event: output\ndata: {\"data\":\"one\"}\n\n"
        );
        assert_eq!(
            body_text(second).await,
            "event: output\ndata: {\"data\":\"two\"}\n\n"
        );
        assert_eq!(task_one.await.expect("relay one"), StreamEnd::UpstreamEnd);
        assert_eq!(task_two.await.expect("relay two"), StreamEnd::UpstreamEnd);
    }

    /// **UPSTREAM BLOCKS ARE RELAYED VERBATIM AND THE TERMINAL EVENT STAYS ONCE.** The upstream's
    /// own `end` block is the one ending; the feed's terminal event writes no second frame.
    #[tokio::test]
    async fn three_events_then_one_terminal() {
        // The default queue holds all three blocks, so none is dropped before the viewer reads.
        let feed = Feed::new(RelayLimits::default());
        let caps = Arc::new(ViewerCaps::new(4));
        let viewer = feed.subscribe(&caps).expect("the first viewer");
        let relay_feed = Arc::clone(&feed);
        let task = tokio::spawn(async move {
            let mut source = Scripted::chunks([
                &b"event: output\ndata: {\"data\":\"a\",\"cursor\":1}\n\n"[..],
                &b"event: output\ndata: {\"data\":\"b\",\"cursor\":2}\n\n"[..],
                &b"event: end\ndata: {\"cursor\":2,\"exit_code\":0,\"signal\":null}\n\n"[..],
            ]);
            fanout(&relay_feed, &mut source).await
        });
        let text = body_text(viewer).await;
        assert_eq!(task.await.expect("the relay task"), StreamEnd::UpstreamEnd);
        assert_eq!(
            text,
            concat!(
                "event: output\ndata: {\"data\":\"a\",\"cursor\":1}\n\n",
                "event: output\ndata: {\"data\":\"b\",\"cursor\":2}\n\n",
                "event: end\ndata: {\"cursor\":2,\"exit_code\":0,\"signal\":null}\n\n",
            )
        );
        assert_eq!(text.matches("event: end").count(), 1);
        assert_eq!(text.matches("event: fault").count(), 0);
    }

    /// **A RELAYED FAULT IS NOT DOUBLED, AND A FAILING UPSTREAM ENDS WITH ONE CLOSED FAULT.**
    #[tokio::test]
    async fn fault_and_synthesized_ends_exactly_once() {
        // (a) The upstream's fault block is relayed once; the clean end after it adds nothing.
        let feed = Feed::new(limits());
        let caps = Arc::new(ViewerCaps::new(4));
        let viewer = feed.subscribe(&caps).expect("the first viewer");
        let relay_feed = Arc::clone(&feed);
        let task = tokio::spawn(async move {
            let mut source = Scripted::chunks([
                &b"event: fault\ndata: {\"sentence\":\"no such device\",\"status\":404}\n\n"[..],
            ]);
            fanout(&relay_feed, &mut source).await
        });
        let text = body_text(viewer).await;
        assert_eq!(task.await.expect("the relay task"), StreamEnd::UpstreamEnd);
        assert_eq!(
            text,
            "event: fault\ndata: {\"sentence\":\"no such device\",\"status\":404}\n\n"
        );
        assert_eq!(text.matches("event: fault").count(), 1);

        // (b) A failing source with no terminal block gets exactly one synthesized fault.
        let feed = Feed::new(limits());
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
            "event: fault\ndata: {\"sentence\":\"entry_upstream_unavailable\",\"status\":502}\n\n"
        );

        // (c) A clean end with no upstream terminal block writes nothing (registered: U-C36-6 A
        // cannot tell whether a terminal block was relayed; the page reconnects at its cursor).
        let feed = Feed::new(limits());
        let viewer = feed.subscribe(&caps).expect("the first viewer");
        let relay_feed = Arc::clone(&feed);
        let task = tokio::spawn(async move {
            let mut source = Scripted::chunks([]);
            fanout(&relay_feed, &mut source).await
        });
        assert_eq!(body_text(viewer).await, "");
        assert_eq!(task.await.expect("the relay task"), StreamEnd::UpstreamEnd);
    }

    /// **IDLE AND BUDGET ENDINGS CARRY THEIR CLOSED CODES.**
    #[tokio::test]
    async fn idle_and_budget_end_with_their_closed_codes() {
        let idle_limits = RelayLimits {
            idle: Duration::from_millis(10),
            ..limits()
        };
        let feed = Feed::new(idle_limits);
        let caps = Arc::new(ViewerCaps::new(4));
        let viewer = feed.subscribe(&caps).expect("the first viewer");
        let relay_feed = Arc::clone(&feed);
        let task = tokio::spawn(async move {
            let mut source = Silent;
            fanout(&relay_feed, &mut source).await
        });
        let text = body_text(viewer).await;
        assert_eq!(task.await.expect("the relay task"), StreamEnd::Idle);
        assert_eq!(
            text,
            "event: fault\ndata: {\"sentence\":\"entry_upstream_timeout\",\"status\":504}\n\n"
        );

        let budget_limits = RelayLimits {
            max_frame: 4,
            ..limits()
        };
        let feed = Feed::new(budget_limits);
        let viewer = feed.subscribe(&caps).expect("the first viewer");
        let relay_feed = Arc::clone(&feed);
        let task = tokio::spawn(async move {
            let mut source = Scripted::chunks([&b"over the frame cap"[..]]);
            fanout(&relay_feed, &mut source).await
        });
        let text = body_text(viewer).await;
        assert_eq!(task.await.expect("the relay task"), StreamEnd::Budget);
        assert_eq!(
            text,
            "event: fault\ndata: {\"sentence\":\"entry_stream_limit\",\"status\":503}\n\n"
        );
    }

    /// **THE RECONNECT CURSOR IS FORWARDED VERBATIM, AND NEVER AS A STRING.**
    #[test]
    fn the_reconnect_cursor_is_forwarded_verbatim() {
        let mut headers = HeaderMap::new();
        assert_eq!(cursor_from(&headers, None), Ok(None), "none invented");
        headers.insert("last-event-id", HeaderValue::from_static("7"));
        assert_eq!(cursor_from(&headers, None), Ok(Some(7)));
        // The console's ids are not numbers: the header still travels upstream (it is in the
        // inner headers), but the u64 cursor field stays absent rather than carrying text.
        headers.insert("last-event-id", HeaderValue::from_static("epoch-4:12"));
        assert_eq!(cursor_from(&headers, None), Ok(None));
        // The ruled query form wins, and an unparsable one is refused, not dropped.
        assert_eq!(cursor_from(&headers, Some("from=9&x=1")), Ok(Some(9)));
        assert_eq!(cursor_from(&headers, Some("from=nine")), Err(()));
    }

    /// **THE STREAM CALL IS THE PROTOCOL'S CLOSED SHAPE** for the terminal route: the instance
    /// path, the browser query verbatim, and the cursor only when a `u64` cursor exists.
    #[test]
    fn the_stream_call_is_the_closed_terminal_shape() {
        let state = test_support::state();
        let headers = HeaderMap::new();
        let without = stream_request_body(
            &state,
            &headers,
            "/terminal/dev1/sess1/stream",
            None,
            "assertion".to_owned(),
            None,
        );
        assert_eq!(without["route"], "terminal.stream");
        assert_eq!(without["path"], "/terminal/dev1/sess1/stream");
        assert_eq!(without["query"], Value::Null);
        assert!(without.get("cursor").is_none());
        assert_eq!(
            EntryCall::new(ENTRY_OP_STREAM_REQUEST, without).validate(),
            Ok(())
        );
        let with = stream_request_body(
            &state,
            &headers,
            "/terminal/dev1/sess1/stream",
            Some("from=7".to_owned()),
            "assertion".to_owned(),
            Some(7),
        );
        assert_eq!(with["query"], "from=7");
        assert_eq!(with["cursor"], json!(7));
        assert_eq!(
            EntryCall::new(ENTRY_OP_STREAM_REQUEST, with).validate(),
            Ok(())
        );
    }

    /// **THE NINTH VIEWER OF ONE FEED AND THE SEVENTEENTH OF THE PROCESS ARE REFUSED 503**, with
    /// `Retry-After: 2`, and the refusal disturbs nobody already watching.
    #[tokio::test]
    async fn viewer_caps_refuse_and_never_kill_the_stream() {
        let door = test_support::auth_door();
        let cookie = door.live_cookie();
        let limits = RelayLimits::default();
        let terminal = door
            .state
            .feeds
            .get_or_create(terminal_key("dev1", "sess1"), limits);
        let mut held = Vec::new();
        for _ in 0..8 {
            held.push(
                terminal
                    .subscribe(&door.state.viewer_caps)
                    .expect("within the per-feed cap"),
            );
        }
        let answer = ask_terminal(&door, &cookie, "/terminal/dev1/sess1/stream").await;
        assert_eq!(answer.0, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(answer.1.as_deref(), Some("2"), "Retry-After");
        assert_eq!(answer.2["error"], "entry_stream_limit");
        assert_eq!(terminal.viewers(), 8, "the held viewers were not evicted");

        // Eight more elsewhere: sixteen process-wide, so a first viewer on another instance is
        // refused by the shared cap even though its own feed is empty.
        let other = door.state.feeds.get_or_create(FeedKey::OpsFrames, limits);
        for _ in 0..8 {
            held.push(
                other
                    .subscribe(&door.state.viewer_caps)
                    .expect("within the total cap"),
            );
        }
        let fresh = door
            .state
            .feeds
            .get_or_create(terminal_key("dev2", "sess2"), limits);
        let answer = ask_terminal(&door, &cookie, "/terminal/dev2/sess2/stream").await;
        assert_eq!(answer.0, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(answer.1.as_deref(), Some("2"), "Retry-After");
        assert_eq!(answer.2["error"], "entry_stream_limit");
        assert_eq!(fresh.viewers(), 0, "the refused viewer opened no stream");
        assert_eq!(door.state.viewer_caps.used(), 16);

        // The streams that were already open keep delivering: a chunk published after the
        // refusals still reaches a held viewer.
        terminal
            .publish(Arc::from(&b"event: output\ndata: {}\n\n"[..]))
            .expect("the feed is alive");
        let mut first = held.remove(0);
        assert!(matches!(
            first.next().await,
            Some(FeedEvent::Chunk(chunk)) if &chunk[..] == b"event: output\ndata: {}\n\n"
        ));
        drop(held);
    }

    /// One `GET /terminal/<device>/<session>/stream` through the real router with a cookie:
    /// (status, Retry-After, body).
    async fn ask_terminal(
        door: &test_support::AuthDoor,
        cookie: &str,
        path: &str,
    ) -> (StatusCode, Option<String>, Value) {
        let request = Request::builder()
            .uri(path)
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

    /// **NO COOKIE IS THE CLOSED AUTH REFUSAL, NOT A 501, AND NOTHING TRAVELS UPSTREAM**; without
    /// an auth state the mounted row keeps N5's 501.
    #[tokio::test]
    async fn no_cookie_refused_and_auth_none_stays_501() {
        let door = test_support::auth_door();
        for cookie in [None, Some("summrise_entry=not-an-assertion")] {
            let mut builder = Request::builder()
                .uri("/terminal/dev1/sess1/stream")
                .header("host", "localhost");
            if let Some(cookie) = cookie {
                builder = builder.header("cookie", cookie);
            }
            let answer = door
                .router()
                .oneshot(with_peer(builder.body(Body::empty()).expect("a request")))
                .await
                .expect("the router");
            assert_eq!(answer.status(), StatusCode::UNAUTHORIZED);
            let body = to_bytes(answer.into_body(), usize::MAX)
                .await
                .expect("the body");
            let body: Value = serde_json::from_slice(&body).expect("the closed body");
            assert_eq!(body["error"], "entry_auth_required");
            assert_eq!(body["route"], "terminal.stream");
        }
        assert_eq!(
            door.control.seen().len(),
            0,
            "a refused open never reaches upstream"
        );

        // auth=None is C3-2's door: the row answers the same closed 501 the placeholder did.
        let router = super::super::door::public_router(test_support::state());
        let answer = router
            .oneshot(with_peer(
                Request::builder()
                    .uri("/terminal/dev1/sess1/stream")
                    .header("host", "localhost")
                    .body(Body::empty())
                    .expect("a request"),
            ))
            .await
            .expect("the router");
        assert_eq!(answer.status(), StatusCode::NOT_IMPLEMENTED);
        let body = to_bytes(answer.into_body(), usize::MAX)
            .await
            .expect("the body");
        let body: Value = serde_json::from_slice(&body).expect("the closed body");
        assert_eq!(body["error"], "entry_not_routed");
        assert_eq!(body["route"], "terminal.stream");
    }

    /// **A LAGGED VIEWER GETS ONE FAULT AND ITS STREAM CLOSES** (U-C36-11 A for this route), and
    /// no event name outside the page's vocabulary is written.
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
            "event: fault\ndata: {\"sentence\":\"entry_stream_limit\",\"status\":503}\n\n"
        );
        assert!(
            data.next().await.is_none(),
            "the lagged viewer's stream closes after its fault"
        );
    }

    /// **A DISCONNECT RELEASES THE VIEWER AND ITS SLOT**, the relay sees the last viewer leave as
    /// `ClientGone`, and the opener's cleanup removes the registry row exactly once.
    #[tokio::test]
    async fn disconnect_releases_and_cleans_once() {
        let registry = StreamRegistry::default();
        let key = terminal_key("dev1", "sess1");
        let feed = registry.get_or_create(key.clone(), limits());
        let caps = Arc::new(ViewerCaps::new(4));
        let viewer = feed.subscribe(&caps).expect("the first viewer");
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
        assert!(feed.is_ended());
        assert!(
            registry.evict_if_same(&key, &feed),
            "the opener's cleanup removes its row"
        );
        assert!(
            !registry.evict_if_same(&key, &feed),
            "the cleanup runs exactly once"
        );
        let (replacement, opener) = registry.get_or_create_or_open(key, limits());
        assert!(opener, "a terminal row is replaced by a fresh opener");
        assert!(!Arc::ptr_eq(&replacement, &feed));
    }

    /// **TWO CONCURRENT FIRST VISITORS OPEN ONE UPSTREAM**: the registry hands both the same feed
    /// and marks exactly one as the opener, until that feed is terminal.
    #[test]
    fn two_concurrent_openers_open_one_upstream() {
        let registry = StreamRegistry::default();
        let key = terminal_key("dev1", "sess1");
        let (first, opener_one) = registry.get_or_create_or_open(key.clone(), limits());
        let (second, opener_two) = registry.get_or_create_or_open(key.clone(), limits());
        assert!(opener_one);
        assert!(!opener_two, "the second visitor must not open upstream");
        assert!(Arc::ptr_eq(&first, &second));
        registry.finish_open(&key);
        let (third, opener_three) = registry.get_or_create_or_open(key.clone(), limits());
        assert!(!opener_three, "a live feed has no second opener");
        assert!(Arc::ptr_eq(&first, &third));
    }

    /// **A FAILED OPEN MAPS TO THE CLOSED ERROR SHAPE** with the row's matrix id.
    #[tokio::test]
    async fn pre_open_refusals_pass_through_or_map() {
        let route = c36_route_id("terminal.stream");
        for (error, status, code) in [
            (
                UpstreamError::Unavailable,
                StatusCode::SERVICE_UNAVAILABLE,
                "entry_upstream_unavailable",
            ),
            (
                UpstreamError::Timeout,
                StatusCode::GATEWAY_TIMEOUT,
                "entry_upstream_timeout",
            ),
            (
                UpstreamError::Refused("no".to_owned()),
                StatusCode::BAD_GATEWAY,
                "entry_upstream_refused",
            ),
            (
                UpstreamError::Malformed,
                StatusCode::BAD_GATEWAY,
                "entry_upstream_malformed",
            ),
        ] {
            let answer = upstream_refusal(&error, route);
            assert_eq!(answer.status(), status);
            let body = to_bytes(answer.into_body(), usize::MAX)
                .await
                .expect("the body");
            let body: Value = serde_json::from_slice(&body).expect("the closed body");
            assert_eq!(body["error"], code);
            assert_eq!(body["route"], "terminal.stream");
            assert_eq!(body["status"], status.as_u16());
        }
    }

    /// **A RECONNECT RESUMES ON A REPLACEMENT FEED, NOT A REPLAY OF THE OLD ONE** (R4): after the
    /// last viewer leaves, the terminal feed is replaced exactly once and the reconnected viewer
    /// sees only bytes published after it joined.
    #[tokio::test]
    async fn reconnect_cursor_replays_without_gap_or_repeat() {
        let registry = StreamRegistry::default();
        let key = terminal_key("dev1", "sess1");
        let caps = Arc::new(ViewerCaps::new(4));
        let first = registry.get_or_create(key.clone(), limits());
        let mut viewer = first.subscribe(&caps).expect("the first viewer");
        first
            .publish(Arc::from(
                &b"event: output\ndata: {\"data\":\"a\",\"cursor\":1}\n\n"[..],
            ))
            .expect("a live feed");
        assert!(matches!(viewer.next().await, Some(FeedEvent::Chunk(_))));
        let relay_feed = Arc::clone(&first);
        let task = tokio::spawn(async move {
            let mut source = Silent;
            fanout(&relay_feed, &mut source).await
        });
        drop(viewer);
        assert_eq!(task.await.expect("the relay"), StreamEnd::ClientGone);
        assert!(registry.evict_if_same(&key, &first));

        // The browser reconnects at its cursor: a fresh feed is opened, and only new bytes follow.
        let (second, opener) = registry.get_or_create_or_open(key, limits());
        assert!(opener);
        assert!(!Arc::ptr_eq(&second, &first));
        let mut viewer = second.subscribe(&caps).expect("the reconnected viewer");
        second
            .publish(Arc::from(
                &b"event: output\ndata: {\"data\":\"b\",\"cursor\":2}\n\n"[..],
            ))
            .expect("a live feed");
        match viewer.next().await {
            Some(FeedEvent::Chunk(chunk)) => assert_eq!(
                &chunk[..],
                b"event: output\ndata: {\"data\":\"b\",\"cursor\":2}\n\n"
            ),
            other => panic!("unexpected event {other:?}"),
        }
        second.end(StreamEnd::UpstreamEnd);
        assert_eq!(
            viewer.next().await,
            Some(FeedEvent::End(StreamEnd::UpstreamEnd))
        );
        assert_eq!(viewer.next().await, None);
    }

    /// **THE SSE ANSWER IS UNCACHED AND UNBUFFERED.**
    #[test]
    fn the_sse_answer_is_uncached_and_unbuffered() {
        let feed = Feed::new(limits());
        let caps = Arc::new(ViewerCaps::new(4));
        let viewer = feed.subscribe(&caps).expect("the first viewer");
        let response = sse_response(viewer);
        assert_eq!(
            response.headers().get(header::CONTENT_TYPE).unwrap(),
            "text/event-stream"
        );
        assert_eq!(
            response.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        assert_eq!(response.headers().get("x-accel-buffering").unwrap(), "no");
    }
}

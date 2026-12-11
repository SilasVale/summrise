//! C3_6 N7: `GET /ops/frames` as the entry door's one bidirectional WebSocket relay.
//!
//! The handler is the upgrade gate (the Origin decision, then the assertion cookie bound to this
//! route's literal path), then the one shared `ops.frames` feed, then one viewer. The first
//! viewer opens the one upstream stream (a `stream.request` for the console's `ops.frames` route)
//! and drives it with [`fanout`]; every later viewer only subscribes, so a second browser never
//! opens a second upstream.
//!
//! Downstream chunks are relayed verbatim as WS text frames. The browser's own text messages are
//! the upstream half: bounded by [`client_message`], peeked only for a `target` switch (the one
//! key the entry reads, to apply the console's switch-rate rule), and written back verbatim as one
//! [`EntryStreamUp`] frame on the stream's own id through the S1 write seam. The entry never
//! parses the page's JSON beyond that peek: the closed set of control kinds is the console receive
//! arm's to judge (GU-N7-2).
//!
//! A message the size bound refuses is not forwarded and does not close the socket; unparseable
//! text is dropped silently; a target switch inside the one-second window is dropped with the
//! console's own refusal ack (GU-N7-3). `Lagged` is silent (GU-N7-4), a non-UTF-8 downstream chunk
//! ends the viewer without an invented frame, and the stream's terminal event closes the socket
//! exactly once.

use std::sync::Arc;
use std::time::Instant;

use axum::extract::ws::{close_code, CloseFrame, Message, WebSocketUpgrade};
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, Request, StatusCode};
use axum::response::Response;
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{json, Map, Value};
use summrise_protocol::{EntryCall, EntryStreamUp, ENTRY_CALL_VERSION, ENTRY_OP_STREAM_REQUEST};

use super::auth::{assertion_text, random_hex, CookieJar, WsGate};
use super::door::{c36_route_id, entry_error, DoorState, FeedKey};
use super::routes::RouteId;
use super::stream::{fanout, FeedEvent, RelayLimits, Viewer};
use super::upstream::UpstreamError;
use super::ws::{
    client_message, origin_allowed, upgrade_allowed, ClientMessage, SwitchLimiter,
    SWITCH_MIN_INTERVAL,
};
use crate::console_entry::{stream_open, StreamUp};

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

/// The ruled capacity refusal (U-C36-13 A): 503, `Retry-After: 2`, the closed error body.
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

/// The closed answer for a failed upstream open, before the socket is upgraded.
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

/// The inner `entry.request.v1` body of the one stream call this handler opens.
///
/// Same ten fields (no cursor: a live WS has no reconnect offset) the one-shot relay builds from
/// the browser request: the cookies and the host are stripped, the assertion travels as the
/// decoded envelope text, and nothing here reads the request path into an answer.
fn stream_request_body(
    state: &DoorState,
    headers: &HeaderMap,
    path: &str,
    query: Option<String>,
    assertion: String,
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
    json!({
        "schema": "entry.request.v1",
        "method": "GET",
        "route": "ops.frames",
        "path": path,
        "query": query,
        "headers": Value::Object(inner_headers),
        "body_b64": Value::Null,
        "assertion": assertion,
        "entry_device": state.identity.public_hex(),
        "request_id": random_hex(16),
    })
}

/// Whether one browser header is stripped before the inner body (the proxy's Q4 set).
fn request_header_stripped(name: &str) -> bool {
    matches!(name, "authorization" | "cookie" | "host" | "content-length")
        || name.starts_with("x-forwarded-")
}

/// The write half the relay loop sends browser messages through: exactly the S1 seam's shape
/// ([`StreamUp::write`]), so the loop never invents an id or a frame of its own.
///
/// [`StreamUp`] is the only production implementation. The tests implement it to capture the
/// frames: minting a real `StreamUp` means installing the process link, one global cell every
/// test in this crate shares, and a test must never race another's link.
trait UpstreamWrite {
    /// Write one upstream frame on this stream's own id.
    fn send_up(
        &self,
        up: EntryStreamUp,
    ) -> impl std::future::Future<Output = Result<(), UpstreamError>> + Send;
}

impl UpstreamWrite for StreamUp {
    fn send_up(
        &self,
        up: EntryStreamUp,
    ) -> impl std::future::Future<Output = Result<(), UpstreamError>> + Send {
        self.write(up)
    }
}

/// One viewer's bidirectional relay: feed events out as WS text, browser text in as upstream
/// frames, until either half ends. Dropping this future drops the viewer (and its cap slot).
async fn serve_viewer<S, W>(
    socket: S,
    mut viewer: Viewer,
    up: Option<W>,
    mut limiter: SwitchLimiter,
    clock: impl Fn() -> Instant,
) where
    S: futures_util::Sink<Message, Error = axum::Error>
        + futures_util::Stream<Item = Result<Message, axum::Error>>
        + Unpin,
    W: UpstreamWrite,
{
    let (mut sink, mut incoming) = socket.split();
    loop {
        tokio::select! {
            message = incoming.next() => match message {
                Some(Ok(Message::Text(text))) => {
                    if !relay_text(text, up.as_ref(), &mut limiter, clock(), &mut sink).await {
                        break;
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                // Binary, ping and pong frames are not the page's control channel: ignored,
                // and the socket stays open.
                Some(Ok(_)) => {}
            },
            event = viewer.next() => match event {
                Some(FeedEvent::Chunk(chunk)) => {
                    // Upstream chunks are JSON text; a non-UTF-8 one cannot become a WS text
                    // frame, and the entry invents no gap or error frame for it: just end.
                    let Ok(text) = String::from_utf8(chunk.to_vec()) else {
                        break;
                    };
                    if sink.send(Message::Text(text)).await.is_err() {
                        break;
                    }
                }
                // The feed already dropped this viewer's oldest rows; the entry writes no
                // event name of its own for that (GU-N7-4).
                Some(FeedEvent::Lagged(_)) => {}
                Some(FeedEvent::End(_)) => {
                    // One normal Close, exactly once, then nothing more is written.
                    let _ = sink
                        .send(Message::Close(Some(CloseFrame {
                            code: close_code::NORMAL,
                            reason: "stream ended".into(),
                        })))
                        .await;
                    break;
                }
                None => break,
            },
        }
    }
}

/// Handle one browser text message: the size bound, the one `target` peek with its switch
/// bound, then one verbatim upstream frame.
///
/// Returns false when the loop must terminate: the upstream write half is closed, and the relay
/// never retries or buffers.
async fn relay_text<W, K>(
    text: String,
    up: Option<&W>,
    limiter: &mut SwitchLimiter,
    now: Instant,
    sink: &mut K,
) -> bool
where
    W: UpstreamWrite,
    K: futures_util::Sink<Message, Error = axum::Error> + Unpin,
{
    let text = match client_message(text) {
        ClientMessage::Forward(text) => text,
        // The closed size refusal (`entry_body_too_large`): nothing is forwarded and the socket
        // stays open, so the next message is still handled.
        ClientMessage::Refuse("entry_body_too_large") => return true,
        ClientMessage::Refuse(_) => return true,
    };
    // Only the stream's opener holds the write half; a later viewer is receive-only.
    let Some(up) = up else { return true };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        // Not JSON: the console's closed set would ignore it, so the entry drops it silently
        // and keeps the socket.
        return true;
    };
    if value.get("target").and_then(Value::as_str).is_some() && !limiter.try_switch(now) {
        // Zero forward inside the one-second window, with the console's own refusal ack
        // (GU-N7-3). A failed ack write is the socket's end, handled by the caller's next send.
        let ack = switch_refusal_ack();
        let _ = sink.send(Message::Text(ack.to_string())).await;
        return true;
    }
    let frame = EntryStreamUp {
        v: ENTRY_CALL_VERSION,
        body: value,
    };
    up.send_up(frame).await.is_ok()
}

/// The console's refusal ack for a target switch inside the one-second window, mirrored
/// verbatim so a page sees one shape whichever end applied the bound (GU-N7-3).
fn switch_refusal_ack() -> Value {
    json!({
        "control": "target",
        "applied": false,
        "reason": "target_switch_rate_limited",
        "next": {
            "action": "wait_and_retry",
            "hint": "a target switch may start a new cast on the device; wait a second and send the same switch again",
            "retry_after_ms": SWITCH_MIN_INTERVAL.as_millis() as u64,
        },
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::pin::Pin;
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll};
    use std::time::Duration;

    use axum::body::{to_bytes, Body};
    use axum::extract::ConnectInfo;
    use axum::http::Request;
    use tower::ServiceExt as _;

    use super::*;
    use crate::entry::door::StreamRegistry;
    use crate::entry::stream::{Feed, StreamEnd, ViewerCaps};
    use crate::entry::test_support;
    use crate::entry::ws::MAX_WS_MESSAGE_BYTES;

    fn limits() -> RelayLimits {
        RelayLimits {
            max_frame: 1024,
            feed_budget: 4096,
            viewer_slots: 64,
            viewers_per_feed: 8,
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

    /// An upgrade request as a browser sends it, with optional Origin, Fetch metadata and
    /// assertion cookie.
    fn upgrade_request(
        origin: Option<&str>,
        fetch_site: Option<&str>,
        cookie: Option<&str>,
    ) -> String {
        let mut request = String::from(
            "GET /ops/frames HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\n\
             Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n",
        );
        if let Some(origin) = origin {
            request.push_str(&format!("Origin: {origin}\r\n"));
        }
        if let Some(site) = fetch_site {
            request.push_str(&format!("Sec-Fetch-Site: {site}\r\n"));
        }
        if let Some(cookie) = cookie {
            request.push_str(&format!("Cookie: {cookie}\r\n"));
        }
        request.push_str("\r\n");
        request
    }

    fn status_line(answer: &str) -> &str {
        answer.lines().next().unwrap_or("")
    }

    fn json_body(answer: &str) -> Value {
        serde_json::from_str(test_support::body(answer)).unwrap_or(Value::Null)
    }

    /// A WS socket scripted by the test: queued incoming messages, recorded outgoing ones.
    struct ScriptedSocket {
        incoming: VecDeque<Message>,
        /// Whether an empty queue is a closed browser socket (`None`) or an idle open one
        /// (pending forever).
        closed: bool,
        sent: Arc<Mutex<Vec<Message>>>,
    }

    impl ScriptedSocket {
        fn idle() -> (ScriptedSocket, Arc<Mutex<Vec<Message>>>) {
            Self::with(Vec::new(), false)
        }

        fn closed(incoming: Vec<Message>) -> (ScriptedSocket, Arc<Mutex<Vec<Message>>>) {
            Self::with(incoming, true)
        }

        fn with(
            incoming: Vec<Message>,
            closed: bool,
        ) -> (ScriptedSocket, Arc<Mutex<Vec<Message>>>) {
            let sent = Arc::new(Mutex::new(Vec::new()));
            (
                ScriptedSocket {
                    incoming: incoming.into(),
                    closed,
                    sent: Arc::clone(&sent),
                },
                sent,
            )
        }
    }

    impl futures_util::Stream for ScriptedSocket {
        type Item = Result<Message, axum::Error>;

        fn poll_next(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            match self.incoming.pop_front() {
                Some(message) => Poll::Ready(Some(Ok(message))),
                None if self.closed => Poll::Ready(None),
                None => Poll::Pending,
            }
        }
    }

    impl futures_util::Sink<Message> for ScriptedSocket {
        type Error = axum::Error;

        fn poll_ready(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), axum::Error>> {
            Poll::Ready(Ok(()))
        }

        fn start_send(self: Pin<&mut Self>, item: Message) -> Result<(), axum::Error> {
            self.sent.lock().unwrap().push(item);
            Ok(())
        }

        fn poll_flush(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), axum::Error>> {
            Poll::Ready(Ok(()))
        }

        fn poll_close(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), axum::Error>> {
            Poll::Ready(Ok(()))
        }
    }

    /// The capture sink: records the upstream frames the loop writes.
    #[derive(Default)]
    struct CaptureWriter {
        sent: Arc<Mutex<Vec<EntryStreamUp>>>,
    }

    impl UpstreamWrite for CaptureWriter {
        async fn send_up(&self, up: EntryStreamUp) -> Result<(), UpstreamError> {
            self.sent.lock().unwrap().push(up);
            Ok(())
        }
    }

    /// Run one loop over a scripted socket and a viewer, returning what each side recorded.
    async fn run_loop(
        socket: ScriptedSocket,
        viewer: Viewer,
        up: Option<CaptureWriter>,
        limiter: SwitchLimiter,
        clock: impl Fn() -> Instant,
    ) -> (Vec<Message>, Vec<EntryStreamUp>) {
        let sent = Arc::clone(&socket.sent);
        let capture = up.as_ref().map(|writer| Arc::clone(&writer.sent));
        serve_viewer(socket, viewer, up, limiter, clock).await;
        let sent = sent.lock().unwrap().clone();
        let frames = capture
            .map(|frames| frames.lock().unwrap().clone())
            .unwrap_or_default();
        (sent, frames)
    }

    /// R1: the Origin decision refuses a missing, opaque, foreign or plain-http origin before
    /// the socket opens, with the ruled 403 and no echo of the request path.
    #[tokio::test]
    async fn upgrade_without_origin_or_same_origin_is_refused() {
        let door = test_support::served_auth_door().await;
        let cookie = door.auth_door.live_cookie();
        for origin in [
            None,
            Some("null"),
            Some("https://evil.example"),
            Some("http://localhost"),
        ] {
            let answer = test_support::https_answer(
                door.address,
                &upgrade_request(origin, None, Some(&cookie)),
            )
            .await;
            assert_eq!(status_line(&answer), "HTTP/1.1 403 Forbidden", "{origin:?}");
            let body = json_body(&answer);
            assert_eq!(body["error"], "entry_cross_origin", "{origin:?}");
            assert_eq!(body["route"], "ops.frames", "{origin:?}");
            assert!(
                !body.to_string().contains("/ops/frames"),
                "no request path is echoed: {body}"
            );
        }
        // No Origin but a same-origin Fetch claim is the one accepted substitute: it passes
        // the origin gate and is then refused by the missing cookie, not the origin.
        let answer = test_support::https_answer(
            door.address,
            &upgrade_request(None, Some("same-origin"), None),
        )
        .await;
        assert_eq!(status_line(&answer), "HTTP/1.1 401 Unauthorized");
    }

    /// R2: with a good origin, a missing or forged assertion is the closed 401 - never a 501
    /// and never an upgraded socket.
    #[tokio::test]
    async fn upgrade_without_valid_cookie_is_refused() {
        let door = test_support::served_auth_door().await;
        for cookie in [None, Some("not-an-assertion")] {
            let answer = test_support::https_answer(
                door.address,
                &upgrade_request(Some("https://localhost"), None, cookie),
            )
            .await;
            assert_eq!(
                status_line(&answer),
                "HTTP/1.1 401 Unauthorized",
                "{cookie:?}"
            );
            let body = json_body(&answer);
            assert_eq!(body["error"], "entry_auth_required", "{cookie:?}");
            assert_eq!(body["route"], "ops.frames", "{cookie:?}");
        }
    }

    /// R2 positive: a good origin and a live cookie get through the gate and the socket
    /// upgrades (101). A viewer already holds the feed, so this connection is not the opener
    /// and attempts no upstream open (there is no console link in this test).
    #[tokio::test]
    async fn upgrade_with_valid_origin_and_cookie_reaches_the_socket() {
        let door = test_support::served_auth_door().await;
        let cookie = door.auth_door.live_cookie();
        let feed = door
            .auth_door
            .state
            .feeds
            .get_or_create(FeedKey::OpsFrames, RelayLimits::default());
        let _held = feed
            .subscribe(&door.auth_door.state.viewer_caps)
            .expect("the held viewer");

        use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
        use tokio_tungstenite::tungstenite::http::HeaderValue as WsHeaderValue;

        let tls = test_support::tls_connect(door.address).await;
        let mut request = format!("wss://localhost:{}/ops/frames", door.address.port())
            .into_client_request()
            .expect("a client request");
        request
            .headers_mut()
            .insert("origin", WsHeaderValue::from_static("https://localhost"));
        request.headers_mut().insert(
            "cookie",
            WsHeaderValue::from_str(&cookie).expect("a cookie"),
        );
        let (mut socket, response) = tokio_tungstenite::client_async(request, tls)
            .await
            .expect("the upgrade");
        assert_eq!(response.status().as_u16(), 101, "the socket upgraded");
        socket.close(None).await.expect("a clean close");
    }

    /// R3: a plain GET (no upgrade headers) is not an upgrade attempt, whatever auth says:
    /// the row's closed 501, with its matrix id and the store policy.
    #[tokio::test]
    async fn plain_get_without_upgrade_stays_closed_501() {
        for router in [
            test_support::auth_door().router(),
            super::super::door::public_router(test_support::state()),
        ] {
            let answer = router
                .oneshot(with_peer(
                    Request::builder()
                        .uri("/ops/frames")
                        .header("host", "localhost")
                        .body(Body::empty())
                        .expect("a request"),
                ))
                .await
                .expect("the router");
            assert_eq!(answer.status(), StatusCode::NOT_IMPLEMENTED);
            assert_eq!(
                answer
                    .headers()
                    .get(header::CACHE_CONTROL)
                    .and_then(|value| value.to_str().ok()),
                Some("no-store")
            );
            let body = to_bytes(answer.into_body(), usize::MAX)
                .await
                .expect("the body");
            let body: Value = serde_json::from_slice(&body).expect("the closed body");
            assert_eq!(body["error"], "entry_not_routed");
            assert_eq!(body["route"], "ops.frames");
        }
    }

    /// R4: downstream chunks are relayed verbatim, and the stream's end writes one normal
    /// Close and nothing after it.
    #[tokio::test]
    async fn downlink_chunks_relay_verbatim_and_close_once() {
        let feed = Feed::new(limits());
        let caps = Arc::new(ViewerCaps::new(4));
        let viewer = feed.subscribe(&caps).expect("the first viewer");
        // Exactly the scaled frame bound is still one relayed chunk (the cap is inclusive).
        let at_cap = vec![b'a'; limits().max_frame];
        feed.publish(Arc::from(at_cap.clone()))
            .expect("a live feed");
        feed.publish(Arc::from(&b"second"[..]))
            .expect("a live feed");
        feed.end(StreamEnd::UpstreamEnd);
        let (socket, _sent) = ScriptedSocket::idle();
        let (sent, _) =
            run_loop(socket, viewer, None, SwitchLimiter::default(), Instant::now).await;
        assert_eq!(
            sent,
            vec![
                Message::Text(String::from_utf8(at_cap).expect("text")),
                Message::Text("second".to_owned()),
                Message::Close(Some(CloseFrame {
                    code: close_code::NORMAL,
                    reason: "stream ended".into(),
                })),
            ],
            "two chunks verbatim, then exactly one Close"
        );

        // A publish the budget cannot fit ends the feed; the viewer gets the one Close and
        // never an invented text frame for it.
        let feed = Feed::new(limits());
        let viewer = feed.subscribe(&caps).expect("the first viewer");
        assert_eq!(
            feed.publish(Arc::from(vec![b'x'; limits().max_frame + 1])),
            Err(StreamEnd::Budget)
        );
        feed.end(StreamEnd::Budget);
        let (socket, _sent) = ScriptedSocket::idle();
        let (sent, _) =
            run_loop(socket, viewer, None, SwitchLimiter::default(), Instant::now).await;
        assert_eq!(sent.len(), 1, "only the Close: {sent:?}");
        assert!(matches!(sent[0], Message::Close(_)));
    }

    /// R5: a non-UTF-8 downstream chunk cannot become a WS text frame; the viewer ends without
    /// an invented gap or error frame.
    #[tokio::test]
    async fn non_utf8_downlink_chunk_ends_viewer_without_invented_frame() {
        let feed = Feed::new(limits());
        let caps = Arc::new(ViewerCaps::new(4));
        let viewer = feed.subscribe(&caps).expect("the first viewer");
        feed.publish(Arc::from(&[0xff, 0xfe][..]))
            .expect("a live feed");
        let (socket, _sent) = ScriptedSocket::idle();
        let (sent, _) =
            run_loop(socket, viewer, None, SwitchLimiter::default(), Instant::now).await;
        assert!(sent.is_empty(), "no invented frame: {sent:?}");
        assert_eq!(feed.viewers(), 0, "the viewer was dropped");
    }

    /// R6: every browser body is forwarded verbatim as one N1 `EntryStreamUp`; the frame id is
    /// the stream's own (owned by the write half, covered at the S1 seam), and the limiter
    /// only hears about target switches.
    #[tokio::test]
    async fn uplink_forward_verbatim_same_id() {
        let feed = Feed::new(limits());
        let caps = Arc::new(ViewerCaps::new(4));
        let viewer = feed.subscribe(&caps).expect("the first viewer");
        let bodies = [
            json!({"target": "dev1"}),
            json!({"keyframe": true}),
            json!({"pause": true}),
            json!({"list_targets": true}),
        ];
        let (socket, _sent) = ScriptedSocket::closed(
            bodies
                .iter()
                .map(|body| Message::Text(body.to_string()))
                .collect(),
        );
        let capture = CaptureWriter::default();
        let frames = Arc::clone(&capture.sent);
        let (sent, _) = run_loop(
            socket,
            viewer,
            Some(capture),
            SwitchLimiter::default(),
            Instant::now,
        )
        .await;
        let frames = frames.lock().unwrap();
        assert_eq!(frames.len(), bodies.len(), "one upstream frame per body");
        for (frame, body) in frames.iter().zip(bodies.iter()) {
            assert_eq!(frame.v, ENTRY_CALL_VERSION);
            assert_eq!(frame.body, *body, "the body is verbatim");
            // The wire shape is the N1 shape, never a hand-built key order.
            let value = serde_json::to_value(frame).expect("the N1 up shape");
            assert_eq!(value["v"], ENTRY_CALL_VERSION);
            assert_eq!(value["body"], *body);
        }
        assert!(sent.is_empty(), "a forwarded message gets no ack: {sent:?}");
    }

    /// R7: the size bound is inclusive at 64 KiB; over it nothing is forwarded and the socket
    /// stays open, and a Binary frame is ignored too.
    #[tokio::test]
    async fn oversize_uplink_refused_but_socket_stays_open() {
        // A JSON object padded to exactly the cap (and one byte over) so the size bound, not
        // the JSON parse, is what decides.
        let padded =
            |len: usize| format!("{{\"k\":\"{}\"}}", "x".repeat(len - "{\"k\":\"\"}".len()));
        let at_cap = padded(MAX_WS_MESSAGE_BYTES);
        let over = padded(MAX_WS_MESSAGE_BYTES + 1);
        let feed = Feed::new(limits());
        let caps = Arc::new(ViewerCaps::new(4));
        let viewer = feed.subscribe(&caps).expect("the first viewer");
        let (socket, _sent) = ScriptedSocket::closed(vec![
            Message::Text(at_cap.clone()),
            Message::Text(over),
            Message::Binary(vec![1, 2, 3]),
            Message::Text(json!({"keyframe": true}).to_string()),
        ]);
        let capture = CaptureWriter::default();
        let frames = Arc::clone(&capture.sent);
        run_loop(
            socket,
            viewer,
            Some(capture),
            SwitchLimiter::default(),
            Instant::now,
        )
        .await;
        let frames = frames.lock().unwrap();
        assert_eq!(frames.len(), 2, "exactly the cap and the small message");
        assert_eq!(
            frames[0].body,
            serde_json::from_str::<Value>(&at_cap).unwrap()
        );
        assert_eq!(frames[1].body, json!({"keyframe": true}));
    }

    /// R8: a second target switch inside the one-second window is not forwarded and answers
    /// the console's refusal ack; after the window the next one forwards again.
    #[tokio::test]
    async fn target_switch_rate_limited_zero_forward() {
        let feed = Feed::new(limits());
        let caps = Arc::new(ViewerCaps::new(4));
        let viewer = feed.subscribe(&caps).expect("the first viewer");
        let start = Instant::now();
        let times: Rc<RefCell<VecDeque<Instant>>> = Rc::new(RefCell::new(VecDeque::from(vec![
            start,
            start + Duration::from_millis(500),
            start + SWITCH_MIN_INTERVAL,
        ])));
        let clock = {
            let times = Rc::clone(&times);
            move || times.borrow_mut().pop_front().unwrap_or(start)
        };
        let (socket, _sent) = ScriptedSocket::closed(
            ["dev1", "dev2", "dev3"]
                .iter()
                .map(|target| Message::Text(json!({ "target": target }).to_string()))
                .collect(),
        );
        let capture = CaptureWriter::default();
        let frames = Arc::clone(&capture.sent);
        let (sent, _) = run_loop(
            socket,
            viewer,
            Some(capture),
            SwitchLimiter::default(),
            clock,
        )
        .await;
        let frames = frames.lock().unwrap();
        assert_eq!(frames.len(), 2, "the half-second switch is not forwarded");
        assert_eq!(frames[0].body, json!({"target": "dev1"}));
        assert_eq!(frames[1].body, json!({"target": "dev3"}));
        let acks: Vec<Value> = sent
            .iter()
            .filter_map(|message| match message {
                Message::Text(text) => serde_json::from_str(text).ok(),
                _ => None,
            })
            .collect();
        assert_eq!(
            acks,
            vec![switch_refusal_ack()],
            "one ack, the console's shape"
        );
    }

    /// R9: text that is not JSON is dropped without closing the socket; JSON the entry does
    /// not judge (an array, a non-string target) is forwarded verbatim - the entry pre-rejects
    /// no closed-set kind, so it cannot drift from the console's own set.
    #[tokio::test]
    async fn uplink_unparseable_text_zero_forward() {
        let feed = Feed::new(limits());
        let caps = Arc::new(ViewerCaps::new(4));
        let viewer = feed.subscribe(&caps).expect("the first viewer");
        let (socket, _sent) = ScriptedSocket::closed(vec![
            Message::Text("not json".to_owned()),
            Message::Text("[1,2]".to_owned()),
            Message::Text("{\"target\":123}".to_owned()),
            Message::Text(json!({"keyframe": true}).to_string()),
        ]);
        let capture = CaptureWriter::default();
        let frames = Arc::clone(&capture.sent);
        run_loop(
            socket,
            viewer,
            Some(capture),
            SwitchLimiter::default(),
            Instant::now,
        )
        .await;
        let frames = frames.lock().unwrap();
        assert_eq!(frames.len(), 3, "only the non-JSON text was dropped");
        assert_eq!(frames[0].body, json!([1, 2]));
        assert_eq!(frames[1].body, json!({"target": 123}));
        assert_eq!(frames[2].body, json!({"keyframe": true}));
    }

    /// R10: two viewers share one feed and its whole sequence; one leaving neither ends the
    /// feed nor costs the other its stream; the registry marks exactly one opener.
    #[tokio::test]
    async fn second_viewer_shares_feed_without_reopen() {
        let feed = Feed::new(limits());
        let caps = Arc::new(ViewerCaps::new(4));
        let first = feed.subscribe(&caps).expect("the first viewer");
        let second = feed.subscribe(&caps).expect("the second viewer");
        feed.publish(Arc::from(&b"one"[..])).expect("a live feed");
        feed.publish(Arc::from(&b"two"[..])).expect("a live feed");
        feed.end(StreamEnd::UpstreamEnd);
        for viewer in [first, second] {
            let (socket, _sent) = ScriptedSocket::idle();
            let (sent, _) =
                run_loop(socket, viewer, None, SwitchLimiter::default(), Instant::now).await;
            assert_eq!(
                sent,
                vec![
                    Message::Text("one".to_owned()),
                    Message::Text("two".to_owned()),
                    Message::Close(Some(CloseFrame {
                        code: close_code::NORMAL,
                        reason: "stream ended".into(),
                    })),
                ],
                "both viewers of the feed see the whole sequence"
            );
        }

        // The first viewer disconnects: one slot is released, the feed is not ended, and the
        // second viewer still receives.
        let feed = Feed::new(limits());
        let first = feed.subscribe(&caps).expect("the first viewer");
        let second = feed.subscribe(&caps).expect("the second viewer");
        let (socket, _sent) = ScriptedSocket::closed(Vec::new());
        run_loop(socket, first, None, SwitchLimiter::default(), Instant::now).await;
        assert_eq!(feed.viewers(), 1);
        assert!(!feed.is_ended(), "one viewer leaving ends nothing");
        feed.publish(Arc::from(&b"after"[..])).expect("a live feed");
        feed.end(StreamEnd::UpstreamEnd);
        let (socket, _sent) = ScriptedSocket::idle();
        let (sent, _) =
            run_loop(socket, second, None, SwitchLimiter::default(), Instant::now).await;
        assert_eq!(sent[0], Message::Text("after".to_owned()));

        // The registry hands the shared key to both and marks exactly one as the opener.
        let registry = StreamRegistry::default();
        let key = FeedKey::OpsFrames;
        let (a, opener_a) = registry.get_or_create_or_open(key.clone(), limits());
        let (b, opener_b) = registry.get_or_create_or_open(key, limits());
        assert!(opener_a);
        assert!(!opener_b, "the second viewer opens no second upstream");
        assert!(Arc::ptr_eq(&a, &b));
    }

    /// R11: the ninth viewer of the feed and the seventeenth of the process are refused before
    /// the upgrade, with the ruled 503, `Retry-After: 2` and the stream-limit code.
    #[tokio::test]
    async fn subscribe_exhaustion_refuses_upgrade_closed() {
        let door = test_support::served_auth_door().await;
        let cookie = door.auth_door.live_cookie();
        let limits = RelayLimits::default();
        let feed = door
            .auth_door
            .state
            .feeds
            .get_or_create(FeedKey::OpsFrames, limits);
        let mut held = Vec::new();
        for _ in 0..8 {
            held.push(
                feed.subscribe(&door.auth_door.state.viewer_caps)
                    .expect("within the per-feed cap"),
            );
        }
        let answer = test_support::https_answer(
            door.address,
            &upgrade_request(Some("https://localhost"), None, Some(&cookie)),
        )
        .await;
        assert_eq!(status_line(&answer), "HTTP/1.1 503 Service Unavailable");
        assert_eq!(test_support::header(&answer, "retry-after"), Some("2"));
        let body = json_body(&answer);
        assert_eq!(body["error"], "entry_stream_limit");
        assert_eq!(body["route"], "ops.frames");
        assert!(!body.to_string().contains("/ops/frames"));
        assert_eq!(feed.viewers(), 8, "the held viewers were not evicted");
        drop(held);

        // Sixteen process-wide viewers elsewhere: the first viewer of an empty feed is refused
        // by the shared cap, not the per-feed one.
        let mut elsewhere = Vec::new();
        for route in [
            FeedKey::Events,
            FeedKey::Terminal {
                device: "d".to_owned(),
                session: "s".to_owned(),
            },
        ] {
            let feed = door.auth_door.state.feeds.get_or_create(route, limits);
            for _ in 0..8 {
                elsewhere.push(
                    feed.subscribe(&door.auth_door.state.viewer_caps)
                        .expect("within the total cap"),
                );
            }
        }
        // A fresh assertion: the verifier's replay log refuses a reused one.
        let cookie = door.auth_door.live_cookie();
        let answer = test_support::https_answer(
            door.address,
            &upgrade_request(Some("https://localhost"), None, Some(&cookie)),
        )
        .await;
        assert_eq!(status_line(&answer), "HTTP/1.1 503 Service Unavailable");
        assert_eq!(test_support::header(&answer, "retry-after"), Some("2"));
        assert_eq!(json_body(&answer)["error"], "entry_stream_limit");
        assert_eq!(door.auth_door.state.viewer_caps.used(), 16);
        drop(elsewhere);
    }
}

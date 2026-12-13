//! The `/ops/frames` stream branch of the entry door (S2): subscribe to the named
//! target's frame hub and carry its broadcast messages as stream chunks.
//!
//! `frames_stream` is the branch the stream dispatch falls into for a `GET /ops/frames`
//! claim; the stream-carrying half and the frame discipline its sink observes stay with
//! the stream half in [`super::stream`]. The frame-discipline tests and the hub tests
//! live beside this module, in its test module.

use axum::body::Body;
use axum::http::StatusCode;
use serde_json::Value;
use summrise_protocol::EntryReply;

use crate::http::AppState;

use super::stream::StreamOpen;

/// The `/ops/frames` stream half: subscribe to the named target's frame hub and carry its
/// broadcast messages as stream chunks.
///
/// `None` means no hub applies (the request names no target and no fixed target is configured),
/// so the caller falls through to the route's ordinary answer. A subscription the registry
/// refuses is the one unary refusal; an opened one is a body that ends after E6.
pub(super) async fn frames_stream(app: &AppState, body: &Value, actor: &str) -> Option<StreamOpen> {
    let requested = body.get("query").and_then(Value::as_str).and_then(|query| {
        query.split('&').find_map(|pair| {
            let (name, value) = pair.split_once('=')?;
            (name == "target" && !value.is_empty()).then(|| value.to_owned())
        })
    });
    match app
        .ops_frames_registry()
        .entry_subscription(app, requested.as_deref())?
    {
        Ok(subscription) => Some(StreamOpen::Opened {
            status: StatusCode::OK,
            actor: actor.to_owned(),
            body: Body::from_stream(subscription.into_stream()),
        }),
        Err(code) => Some(StreamOpen::Refused {
            reply: EntryReply::refused(code),
            actor: Some(actor.to_owned()),
        }),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::body::Body;
    use axum::Router;
    use serde_json::{json, Value};
    use summrise_protocol::{EntryCall, EntryReply, EntryStreamFrame, EntryStreamUp, StreamKind};

    use crate::entry::http_dispatch::base64_encode;
    use crate::http::AppState;

    use super::super::stream::{stream_cursor, stream_up_receive, StreamUpOutcome};
    use super::super::tests::{caller_id, console, http_call, minted_assertion, NOW};
    use super::super::{
        build_handlers, handler, verify_assertion, EntryStreamHandler, EntryStreamSink,
        EntryStreamUpHandler, FeedKey, MAX_ENTRY_STREAM_IN_FLIGHT,
    };
    use super::frames_stream;

    // --- C3-6 N2: stream.request dispatch (l432 R-N2-1..8, 11, 12; R-N2-3 per
    // the L911 route-admission exemption: mirror http non-empty, no literal table) ---

    fn stream_body(assertion: &str, route: &str, path: &str, request_id: &str) -> Value {
        http_call(assertion, "GET", route, path, None, request_id)
    }

    fn collecting_sink() -> (
        EntryStreamSink,
        Arc<std::sync::Mutex<Vec<EntryStreamFrame>>>,
    ) {
        let frames = Arc::new(std::sync::Mutex::new(Vec::new()));
        let held = Arc::clone(&frames);
        (
            Arc::new(move |frame| {
                let held = Arc::clone(&held);
                Box::pin(async move {
                    held.lock().unwrap().push(frame);
                    true
                })
            }),
            frames,
        )
    }

    fn stream_handlers(
        router: Router,
        app: &AppState,
    ) -> (EntryStreamHandler, EntryStreamUpHandler) {
        let built = build_handlers(router, Arc::clone(app), true, false);
        (built.stream, built.stream_up)
    }

    fn scripted_router(items: Vec<Result<axum::body::Bytes, std::io::Error>>) -> Router {
        let slot = Arc::new(std::sync::Mutex::new(Some(items)));
        Router::new().route(
            "/stream-test",
            axum::routing::get(move || {
                let slot = Arc::clone(&slot);
                async move {
                    let items = slot.lock().unwrap().take().expect("one scripted call");
                    let stream = futures_util::stream::iter(items);
                    axum::http::Response::builder()
                        .status(200)
                        .header("content-type", "text/event-stream")
                        .body(Body::from_stream(stream))
                        .expect("a response")
                }
            }),
        )
    }

    fn chunk_frame(seq: u64, body: &[u8]) -> EntryStreamFrame {
        EntryStreamFrame {
            v: summrise_protocol::ENTRY_CALL_VERSION,
            kind: StreamKind::Chunk,
            seq,
            body_b64: Some(base64_encode(body)),
            code: None,
        }
    }

    /// The frame discipline a stream sink observes, asserted from the frames alone: every sent
    /// frame is one the protocol's own `validate()` accepts, `seq` is dense from 0, and exactly
    /// one terminal frame (`end` or `error`) closes the stream as its last frame - an `error`
    /// terminal is never followed by an `end`.
    fn assert_stream_frame_discipline(frames: &[EntryStreamFrame]) {
        assert!(!frames.is_empty(), "a stream sends at least one frame");
        for (index, frame) in frames.iter().enumerate() {
            assert!(
                frame.validate().is_ok(),
                "frame {index} passes EntryStreamFrame::validate(): {frame:?}"
            );
            assert_eq!(
                frame.seq, index as u64,
                "seq is dense from 0 (frame {index}): {frames:?}"
            );
        }
        let terminals: Vec<usize> = frames
            .iter()
            .enumerate()
            .filter(|(_, frame)| frame.kind != StreamKind::Chunk)
            .map(|(index, _)| index)
            .collect();
        assert_eq!(terminals.len(), 1, "exactly one terminal frame: {frames:?}");
        assert_eq!(
            terminals[0],
            frames.len() - 1,
            "nothing is sent after the terminal: {frames:?}"
        );
        if frames[terminals[0]].kind == StreamKind::Error {
            assert!(
                !frames.iter().any(|frame| frame.kind == StreamKind::End),
                "an error terminal is never followed by an end: {frames:?}"
            );
        }
    }

    #[tokio::test]
    async fn stream_sends_three_sse_chunks_in_order_then_one_end() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let _ = AtomicUsize::new(0);
        let _ = Ordering::Relaxed;
        let (console, _dir) = console();
        let app = console.app();
        let minted = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&minted).await;
        // Gated inner: first chunk immediate, the tail waits on the test's gate,
        // so a drained (collect-then-send) implementation cannot pass.
        let (gate_tx, gate_rx) =
            tokio::sync::mpsc::channel::<Result<axum::body::Bytes, std::io::Error>>(4);
        let slot = Arc::new(std::sync::Mutex::new(Some(gate_rx)));
        let router = Router::new().route(
            "/stream-test",
            axum::routing::get(move || {
                let slot = Arc::clone(&slot);
                async move {
                    let rx = slot.lock().unwrap().take().expect("one gated call");
                    struct State {
                        first: Option<Result<axum::body::Bytes, std::io::Error>>,
                        rx: tokio::sync::mpsc::Receiver<Result<axum::body::Bytes, std::io::Error>>,
                    }
                    let state = State {
                        first: Some(Ok(axum::body::Bytes::from_static(b"one\n"))),
                        rx,
                    };
                    let stream = futures_util::stream::unfold(state, |mut state| async move {
                        if let Some(item) = state.first.take() {
                            Some((item, state))
                        } else {
                            state.rx.recv().await.map(|item| (item, state))
                        }
                    });
                    axum::http::Response::builder()
                        .status(200)
                        .header("content-type", "text/event-stream")
                        .body(Body::from_stream(stream))
                        .expect("a response")
                }
            }),
        );
        let (stream_handler, _up) = stream_handlers(router, &app);
        let (sink, frames) = collecting_sink();
        let call = EntryCall::new(
            summrise_protocol::ENTRY_OP_STREAM_REQUEST,
            stream_body(
                &assertion,
                "events.stream",
                "/stream-test",
                "11111111111111111111111111111111",
            ),
        );
        let task = tokio::spawn(stream_handler(caller_id(), call, sink));
        // The first chunk must arrive while the inner tail is still gated.
        let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(5);
        loop {
            if !frames.lock().unwrap().is_empty() {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "first chunk precedes inner end (no drain)"
            );
            tokio::task::yield_now().await;
        }
        gate_tx
            .send(Ok(axum::body::Bytes::from_static(b"two\n")))
            .await
            .unwrap();
        gate_tx
            .send(Ok(axum::body::Bytes::from_static(b"three\n")))
            .await
            .unwrap();
        drop(gate_tx);
        let outcome = tokio::time::timeout(tokio::time::Duration::from_secs(5), task)
            .await
            .expect("the stream completes")
            .expect("the stream task joins");
        assert_eq!(outcome, None, "an opened stream sends no unary reply");
        let frames = frames.lock().unwrap();
        assert_eq!(
            frames.len(),
            4,
            "three chunks and exactly one end: {frames:?}"
        );
        assert_eq!(frames[0], chunk_frame(0, b"one\n"));
        assert_eq!(frames[1], chunk_frame(1, b"two\n"));
        assert_eq!(frames[2], chunk_frame(2, b"three\n"));
        assert_eq!(
            frames[3],
            EntryStreamFrame {
                v: summrise_protocol::ENTRY_CALL_VERSION,
                kind: StreamKind::End,
                seq: 3,
                body_b64: None,
                code: None,
            }
        );
    }

    #[tokio::test]
    async fn assertion_failure_sends_zero_stream_frames() {
        let (console, _dir) = console();
        let app = console.app();
        let minted = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&minted).await;
        let mut forged: Value = serde_json::from_str(&assertion).expect("an envelope");
        let signature = forged["signature"]
            .as_str()
            .expect("a signature")
            .to_owned();
        let (first, rest) = signature.split_at(1);
        forged["signature"] =
            Value::String(format!("{}{rest}", if first == "0" { "1" } else { "0" }));
        let router = scripted_router(vec![Ok(axum::body::Bytes::from_static(b"x"))]);
        let (stream_handler, _up) = stream_handlers(router, &app);
        let (sink, frames) = collecting_sink();
        let outcome = stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(
                    &forged.to_string(),
                    "events.stream",
                    "/stream-test",
                    "22222222222222222222222222222222",
                ),
            ),
            sink,
        )
        .await;
        assert_eq!(outcome, Some(EntryReply::refused("bad_assertion")));
        assert!(frames.lock().unwrap().is_empty(), "zero stream frames");
    }

    #[tokio::test]
    async fn route_admission_mirrors_http_non_empty_per_l911() {
        let (console, _dir) = console();
        let app = console.app();
        let minted = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&minted).await;
        let router = scripted_router(vec![Ok(axum::body::Bytes::from_static(b"data: 1\n\n"))]);
        let (stream_handler, _up) = stream_handlers(router, &app);
        // Empty route: refused at the shape layer, zero frames (mirror http).
        let (sink, frames) = collecting_sink();
        let refused = stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(
                    &assertion,
                    "",
                    "/stream-test",
                    "33333333333333333333333333333333",
                ),
            ),
            sink,
        )
        .await;
        assert_eq!(refused, Some(EntryReply::refused("malformed")));
        assert!(frames.lock().unwrap().is_empty());
        // A non-empty route outside the http forwardable table is admitted:
        // L911 admits mirror-http-non-empty, no literal closed table.
        let (sink, frames) = collecting_sink();
        let opened = stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(
                    &assertion,
                    "terminal.stream",
                    "/stream-test",
                    "44444444444444444444444444444444",
                ),
            ),
            sink,
        )
        .await;
        assert_eq!(
            opened, None,
            "the stream opened: admitted by non-empty route"
        );
        assert_eq!(frames.lock().unwrap().len(), 2, "one chunk and one end");
    }

    #[tokio::test]
    async fn inner_stream_error_yields_exactly_one_error_terminal() {
        let (console, _dir) = console();
        let app = console.app();
        let minted = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&minted).await;
        let router = scripted_router(vec![
            Ok(axum::body::Bytes::from_static(b"a")),
            Err(std::io::Error::other("boom")),
            Ok(axum::body::Bytes::from_static(b"b")),
        ]);
        let (stream_handler, _up) = stream_handlers(router, &app);
        let (sink, frames) = collecting_sink();
        let outcome = stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(
                    &assertion,
                    "events.stream",
                    "/stream-test",
                    "55555555555555555555555555555555",
                ),
            ),
            sink,
        )
        .await;
        assert_eq!(outcome, None);
        let frames = frames.lock().unwrap();
        assert_eq!(
            frames.len(),
            2,
            "one chunk then exactly one error: {frames:?}"
        );
        assert_eq!(frames[0], chunk_frame(0, b"a"));
        assert_eq!(
            frames[1],
            EntryStreamFrame {
                v: summrise_protocol::ENTRY_CALL_VERSION,
                kind: StreamKind::Error,
                seq: 1,
                body_b64: None,
                code: Some("malformed".to_owned()),
            }
        );
    }

    #[test]
    fn stream_up_positive_forwards_once_unknown_kind_and_ownerless_forward_nothing() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = Arc::new(AtomicUsize::new(0));
        let seen: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (calls_fwd, seen_fwd) = (Arc::clone(&calls), Arc::clone(&seen));
        let forward = move |key: &FeedKey| {
            calls_fwd.fetch_add(1, Ordering::SeqCst);
            seen_fwd.lock().unwrap().push(key.target().to_owned());
            true
        };
        let key = FeedKey::new("cdp-1");
        let up = |body: Value| EntryStreamUp {
            v: summrise_protocol::ENTRY_CALL_VERSION,
            body,
        };
        // Positive: registered {keyframe:true} forwards exactly once.
        assert_eq!(
            stream_up_receive(Some(&key), &up(json!({"keyframe": true})), &forward),
            StreamUpOutcome::Forwarded
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(seen.lock().unwrap().as_slice(), ["cdp-1"]);
        // Unknown kind, wrong shape and ownerless: zero forwards.
        for (label, owner, body) in [
            ("unknown kind", Some(&key), json!({"bogus": true})),
            ("wrong value type", Some(&key), json!({"keyframe": "x"})),
            ("ownerless", None, json!({"keyframe": true})),
            ("non-object body", Some(&key), json!(["keyframe"])),
        ] {
            assert_eq!(
                stream_up_receive(owner, &up(body), &forward),
                StreamUpOutcome::Ignored,
                "{label} forwards nothing"
            );
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1, "still exactly one forward");
        // {pause}/{target} on a registered stream: registered, zero forwarded (C2 half-gate).
        for body in [json!({"pause": true}), json!({"target": "cdp-2"})] {
            assert_eq!(
                stream_up_receive(Some(&key), &up(body), &forward),
                StreamUpOutcome::RegisteredNoForward
            );
        }
        // A registered stream whose feed is gone forwarded nothing: the feed's answer is the
        // outcome, never a claimed Forwarded.
        let closed = |_: &FeedKey| false;
        assert_eq!(
            stream_up_receive(Some(&key), &up(json!({"keyframe": true})), &closed),
            StreamUpOutcome::Ignored,
            "a closed feed is not Forwarded"
        );
        assert_eq!(
            stream_up_receive(None, &up(json!({"pause": true})), &forward),
            StreamUpOutcome::Ignored,
            "ownerless pause is not registered"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn chunk_over_cap_refused_never_truncated() {
        let (console, _dir) = console();
        let app = console.app();
        let minted = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&minted).await;
        // Exactly at the cap: the frame validates and is delivered whole, never truncated.
        // The payload length is derived from the frame's own serialized overhead, so the
        // boundary is the protocol constant's, never a hardcoded number.
        let base = serde_json::to_vec(&chunk_frame(0, b""))
            .expect("the frame serializes")
            .len();
        let pad = summrise_protocol::MAX_ENTRY_STREAM_CHUNK_BYTES - base;
        assert_eq!(
            pad % 4,
            0,
            "a real base64 payload is 4-aligned and fills the cap exactly: {pad}"
        );
        let at_cap = vec![b'x'; pad / 4 * 3];
        assert_eq!(
            base64_encode(&at_cap).len(),
            pad,
            "the encoded payload is exactly the cap's remainder"
        );
        let router = scripted_router(vec![Ok(axum::body::Bytes::from(at_cap.clone()))]);
        let (stream_handler, _up) = stream_handlers(router, &app);
        let (sink, frames) = collecting_sink();
        let outcome = stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(
                    &assertion,
                    "events.stream",
                    "/stream-test",
                    "61616161616161616161616161616161",
                ),
            ),
            sink,
        )
        .await;
        assert_eq!(outcome, None);
        {
            // The guard's own scope ends before the next await: a held lock across one is
            // exactly what the next case would trip on.
            let frames = frames.lock().unwrap();
            assert_eq!(frames.len(), 2, "exactly one chunk and one end");
            assert_eq!(
                frames[0],
                chunk_frame(0, &at_cap),
                "the at-cap chunk is intact, never truncated"
            );
            assert_eq!(
                frames[1],
                EntryStreamFrame {
                    v: summrise_protocol::ENTRY_CALL_VERSION,
                    kind: StreamKind::End,
                    seq: 1,
                    body_b64: None,
                    code: None,
                },
                "exactly one end, no error terminal"
            );
            assert_eq!(
                serde_json::to_vec(&frames[0])
                    .expect("the frame serializes")
                    .len(),
                summrise_protocol::MAX_ENTRY_STREAM_CHUNK_BYTES,
                "the accepted chunk sits exactly on the per-chunk cap"
            );
            assert_stream_frame_discipline(&frames);
        }
        let router = scripted_router(vec![
            Ok(axum::body::Bytes::from_static(b"ok")),
            Ok(axum::body::Bytes::from(vec![b'x'; 1_600_000])),
        ]);
        let (stream_handler, _up) = stream_handlers(router, &app);
        let (sink, frames) = collecting_sink();
        let outcome = stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(
                    &assertion,
                    "events.stream",
                    "/stream-test",
                    "66666666666666666666666666666666",
                ),
            ),
            sink,
        )
        .await;
        assert_eq!(outcome, None);
        let frames = frames.lock().unwrap();
        assert_eq!(
            frames.len(),
            2,
            "prefix chunk, then the refusal terminal: {frames:?}"
        );
        assert_eq!(
            frames[0],
            chunk_frame(0, b"ok"),
            "the prefix is intact, not truncated"
        );
        assert_eq!(frames[1].kind, StreamKind::Error);
        assert_eq!(frames[1].code.as_deref(), Some("malformed"));
        assert_eq!(frames[1].seq, 1);
        assert_eq!(frames[1].body_b64, None, "the terminal carries no body");
        assert!(
            frames.iter().all(|frame| frame.kind != StreamKind::End),
            "no end after the error terminal: {frames:?}"
        );
        assert_stream_frame_discipline(&frames);
    }

    #[tokio::test]
    async fn stream_open_writes_exactly_one_audit_row() {
        let (console, _dir) = console();
        let app = console.app();
        let minted = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&minted).await;
        let principal =
            verify_assertion(&app, &assertion, NOW).expect("the minted assertion verifies");
        let router = scripted_router(vec![
            Ok(axum::body::Bytes::from_static(b"a")),
            Ok(axum::body::Bytes::from_static(b"b")),
            Ok(axum::body::Bytes::from_static(b"c")),
        ]);
        let (stream_handler, _up) = stream_handlers(router, &app);
        let (sink, _frames) = collecting_sink();
        let opened = stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(
                    &assertion,
                    "events.stream",
                    "/stream-test",
                    "77777777777777777777777777777777",
                ),
            ),
            sink,
        )
        .await;
        assert_eq!(opened, None);
        let (sink, _frames) = collecting_sink();
        let refused = stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(
                    &assertion,
                    "",
                    "/stream-test",
                    "88888888888888888888888888888888",
                ),
            ),
            sink,
        )
        .await;
        assert_eq!(refused, Some(EntryReply::refused("malformed")));
        let rows = app.audit.newest_blocking(100);
        let for_trace = |trace: &str| {
            rows.iter()
                .filter(|row| row["kind"] == "entry_route" && row["trace"] == trace)
                .collect::<Vec<_>>()
        };
        let opened_rows = for_trace("77777777777777777777777777777777");
        assert_eq!(
            opened_rows.len(),
            1,
            "one row for three chunks: {opened_rows:?}"
        );
        assert_eq!(opened_rows[0]["status"], 200);
        assert_eq!(opened_rows[0]["actor"], principal.principal.as_hex());
        assert_eq!(opened_rows[0]["device_id"], "cd".repeat(32));
        let refused_rows = for_trace("88888888888888888888888888888888");
        assert_eq!(refused_rows.len(), 1, "validate refusal writes one row");
        assert_eq!(refused_rows[0]["status"], 0);
        assert_eq!(refused_rows[0]["detail"], "malformed");
        assert!(
            refused_rows[0]
                .get("actor")
                .is_none_or(|actor| actor.is_null()),
            "no verified actor on a validate refusal"
        );
        // A stream refused at verification writes its one row too, actorless.
        let mut forged: Value = serde_json::from_str(&assertion).expect("an envelope");
        let signature = forged["signature"]
            .as_str()
            .expect("a signature")
            .to_owned();
        let (first, rest) = signature.split_at(1);
        forged["signature"] =
            Value::String(format!("{}{rest}", if first == "0" { "1" } else { "0" }));
        let (sink, _frames) = collecting_sink();
        let refused = stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(
                    &forged.to_string(),
                    "events.stream",
                    "/stream-test",
                    "dddddddddddddddddddddddddddddddd",
                ),
            ),
            sink,
        )
        .await;
        assert_eq!(refused, Some(EntryReply::refused("bad_assertion")));
        let rows = app.audit.newest_blocking(100);
        let verify_rows: Vec<_> = rows
            .iter()
            .filter(|row| {
                row["kind"] == "entry_route" && row["trace"] == "dddddddddddddddddddddddddddddddd"
            })
            .collect();
        assert_eq!(
            verify_rows.len(),
            1,
            "one row for a verification refusal: {verify_rows:?}"
        );
        assert_eq!(verify_rows[0]["status"], 0);
        assert_eq!(verify_rows[0]["detail"], "bad_assertion");
        assert!(
            verify_rows[0]
                .get("actor")
                .is_none_or(|actor| actor.is_null()),
            "no verified actor on a verification refusal"
        );
    }

    #[tokio::test]
    async fn stream_open_over_inflight_cap_refused() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (console, _dir) = console();
        let app = console.app();
        let minted = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&minted).await;
        let entered = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(tokio::sync::Barrier::new(MAX_ENTRY_STREAM_IN_FLIGHT + 1));
        let (entered_h, barrier_h) = (Arc::clone(&entered), Arc::clone(&barrier));
        let router = Router::new().route(
            "/stream-test",
            axum::routing::get(move || {
                let entered_h = Arc::clone(&entered_h);
                let barrier_h = Arc::clone(&barrier_h);
                async move {
                    entered_h.fetch_add(1, Ordering::SeqCst);
                    barrier_h.wait().await;
                    axum::http::Response::builder()
                        .status(200)
                        .body(Body::from("x"))
                        .expect("a response")
                }
            }),
        );
        let (stream_handler, _up) = stream_handlers(router, &app);
        let mut tasks = Vec::new();
        for index in 0..MAX_ENTRY_STREAM_IN_FLIGHT {
            let request_id = format!("{index:032x}");
            let (sink, _frames) = collecting_sink();
            let call = EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(&assertion, "events.stream", "/stream-test", &request_id),
            );
            tasks.push(tokio::spawn(stream_handler(caller_id(), call, sink)));
        }
        // All sixteen are inside the router, holding permits.
        let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(5);
        while entered.load(Ordering::SeqCst) < MAX_ENTRY_STREAM_IN_FLIGHT {
            assert!(
                tokio::time::Instant::now() < deadline,
                "sixteen streams entered"
            );
            tokio::task::yield_now().await;
        }
        let (sink, frames) = collecting_sink();
        let refused = stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(
                    &assertion,
                    "events.stream",
                    "/stream-test",
                    "99999999999999999999999999999999",
                ),
            ),
            sink,
        )
        .await;
        assert_eq!(
            refused,
            Some(EntryReply::refused("too_many_in_flight")),
            "the seventeenth stream is refused at the shared cap"
        );
        assert!(
            frames.lock().unwrap().is_empty(),
            "zero frames for the refused stream"
        );
        barrier.wait().await;
        for task in tasks {
            let outcome = tokio::time::timeout(tokio::time::Duration::from_secs(5), task)
                .await
                .expect("opens complete")
                .expect("open tasks join");
            assert_eq!(outcome, None);
        }
        assert_eq!(entered.load(Ordering::SeqCst), MAX_ENTRY_STREAM_IN_FLIGHT);
    }

    #[tokio::test]
    async fn sink_closed_mid_stream_stops_and_drops_inner() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let (console, _dir) = console();
        let app = console.app();
        let minted = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&minted).await;
        let dropped = Arc::new(AtomicBool::new(false));
        let (gate_tx, gate_rx) =
            tokio::sync::mpsc::channel::<Result<axum::body::Bytes, std::io::Error>>(2);
        let slot = Arc::new(std::sync::Mutex::new(Some(gate_rx)));
        let dropped_h = Arc::clone(&dropped);
        struct DropFlag(Arc<AtomicBool>);
        impl Drop for DropFlag {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let router = Router::new().route(
            "/stream-test",
            axum::routing::get(move || {
                let slot = Arc::clone(&slot);
                let dropped_h = Arc::clone(&dropped_h);
                async move {
                    let rx = slot.lock().unwrap().take().expect("one gated call");
                    struct State {
                        first: Option<Result<axum::body::Bytes, std::io::Error>>,
                        rx: tokio::sync::mpsc::Receiver<Result<axum::body::Bytes, std::io::Error>>,
                        _flag: DropFlag,
                    }
                    let state = State {
                        first: Some(Ok(axum::body::Bytes::from_static(b"one"))),
                        rx,
                        _flag: DropFlag(dropped_h),
                    };
                    let stream = futures_util::stream::unfold(state, |mut state| async move {
                        if let Some(item) = state.first.take() {
                            Some((item, state))
                        } else {
                            state.rx.recv().await.map(|item| (item, state))
                        }
                    });
                    axum::http::Response::builder()
                        .status(200)
                        .header("content-type", "text/event-stream")
                        .body(Body::from_stream(stream))
                        .expect("a response")
                }
            }),
        );
        let (stream_handler, _up) = stream_handlers(router, &app);
        // Scripted sink: the second send reports the sink dead (I1).
        let attempts = Arc::new(AtomicUsize::new(0));
        let attempts_h = Arc::clone(&attempts);
        let sink: EntryStreamSink = Arc::new(move |frame| {
            let attempts_h = Arc::clone(&attempts_h);
            Box::pin(async move {
                let _ = frame;
                attempts_h.fetch_add(1, Ordering::SeqCst) == 0
            })
        });
        let task = tokio::spawn(stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                stream_body(
                    &assertion,
                    "events.stream",
                    "/stream-test",
                    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                ),
            ),
            sink,
        ));
        let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(5);
        while attempts.load(Ordering::SeqCst) < 1 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the first chunk was sent"
            );
            tokio::task::yield_now().await;
        }
        gate_tx
            .send(Ok(axum::body::Bytes::from_static(b"two")))
            .await
            .unwrap();
        let outcome = tokio::time::timeout(tokio::time::Duration::from_secs(5), task)
            .await
            .expect("the stream stops when the sink dies, without draining the tail")
            .expect("the stream task joins");
        assert_eq!(outcome, None);
        assert_eq!(
            attempts.load(Ordering::SeqCst),
            2,
            "one delivered chunk, one refused send, no terminal retry storm"
        );
        assert!(
            dropped.load(Ordering::SeqCst),
            "the inner stream was dropped"
        );
    }

    #[tokio::test]
    async fn stream_cursor_registered_passthrough() {
        let (console, _dir) = console();
        let app = console.app();
        let minted = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&minted).await;
        let router = scripted_router(vec![Ok(axum::body::Bytes::from_static(b"x"))]);
        let (stream_handler, _up) = stream_handlers(router, &app);
        let mut body = stream_body(
            &assertion,
            "events.stream",
            "/stream-test",
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        );
        body.as_object_mut()
            .unwrap()
            .insert("cursor".to_owned(), json!(42));
        assert_eq!(
            stream_cursor(&body),
            Some(42),
            "the validated cursor passes through"
        );
        let (sink, frames) = collecting_sink();
        let opened = stream_handler(
            caller_id(),
            EntryCall::new(summrise_protocol::ENTRY_OP_STREAM_REQUEST, body),
            sink,
        )
        .await;
        assert_eq!(
            opened, None,
            "a cursor stream opens; ?from= mapping stays N8"
        );
        {
            let frames = frames.lock().unwrap();
            assert_eq!(frames.len(), 2);
            assert_stream_frame_discipline(&frames);
        }
        // A cursor of the wrong type is refused by the frame-shape layer, zero frames.
        let mut bad = stream_body(
            &assertion,
            "events.stream",
            "/stream-test",
            "cccccccccccccccccccccccccccccccc",
        );
        bad.as_object_mut()
            .unwrap()
            .insert("cursor".to_owned(), json!("42"));
        assert_eq!(stream_cursor(&bad), None);
        let (sink, frames) = collecting_sink();
        let refused = stream_handler(
            caller_id(),
            EntryCall::new(summrise_protocol::ENTRY_OP_STREAM_REQUEST, bad),
            sink,
        )
        .await;
        assert_eq!(refused, Some(EntryReply::refused("malformed")));
        assert!(frames.lock().unwrap().is_empty());
    }

    // --- S2: the `/ops/frames` stream half reads the frame hub ---

    /// One `stream.request` body for the WS-only frames route, with its `?target=` query.
    fn frames_body(assertion: &str, query: Option<&str>, request_id: &str) -> Value {
        let mut body = stream_body(assertion, "ops.frames", "/ops/frames", request_id);
        body["query"] = match query {
            Some(query) => json!(query),
            None => Value::Null,
        };
        body
    }

    /// The JSON one stream chunk carried, decoded from its base64 body.
    fn chunk_json(frame: &EntryStreamFrame) -> Value {
        let bytes = crate::captures::decode_base64(
            frame.body_b64.as_deref().expect("a chunk carries a body"),
        )
        .expect("the chunk body is base64");
        serde_json::from_slice(&bytes).expect("the chunk body is JSON")
    }

    #[tokio::test]
    async fn frames_stream_relays_hub_messages_and_ends_after_e6() {
        let (console, _dir) = console();
        let app = console.app();
        let minted = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&minted).await;
        let registry = app.ops_frames_registry().clone();
        registry.install_test_feed("t1");
        let (stream_handler, _up) = stream_handlers(console.router(), &app);
        let (sink, frames) = collecting_sink();
        let task = tokio::spawn(stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                frames_body(
                    &assertion,
                    Some("target=t1"),
                    "77777777777777777777777777777777",
                ),
            ),
            sink,
        ));
        // The handler takes its subscription asynchronously: a broadcast with no receiver
        // drops a message, so a publish waits for the viewer count it creates.
        let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(5);
        while registry.counts().viewers != 1 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the frame subscription is taken"
            );
            tokio::task::yield_now().await;
        }
        registry.publish_test("t1", json!({ "frame": { "frame_id": "dev:1:7" } }));
        registry.publish_test("t1", json!({ "gap": { "reason": "relay_rejected" } }));
        registry.publish_test(
            "t1",
            json!({
                "empty_state": { "code": "E6-no-managed-chrome", "key": "E6" },
                "transport": "none",
                "label": "no managed Chrome pack",
            }),
        );
        let outcome = tokio::time::timeout(tokio::time::Duration::from_secs(5), task)
            .await
            .expect("E6 ends the stream")
            .expect("the stream task joins");
        assert_eq!(outcome, None, "an opened stream sends no unary reply");
        let frames = frames.lock().unwrap();
        assert_stream_frame_discipline(&frames);
        assert_eq!(
            frames.len(),
            4,
            "two hub messages, E6 and one end: {frames:?}"
        );
        assert_eq!(chunk_json(&frames[0])["frame"]["frame_id"], "dev:1:7");
        assert_eq!(chunk_json(&frames[1])["gap"]["reason"], "relay_rejected");
        assert_eq!(
            chunk_json(&frames[2])["empty_state"]["key"],
            "E6",
            "E6 is relayed verbatim"
        );
        assert_eq!(frames[3].kind, StreamKind::End);
        assert_eq!(
            registry.counts().viewers,
            0,
            "the subscription is released with the body"
        );
    }

    #[tokio::test]
    async fn frames_stream_refuses_when_the_hub_is_full() {
        let (console, _dir) = console();
        let app = console.app();
        let minted = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&minted).await;
        let registry = app.ops_frames_registry().clone();
        registry.install_test_feed("t1");
        let held = registry.fill_test_viewers(&app, "t1");
        let (stream_handler, _up) = stream_handlers(console.router(), &app);
        let (sink, frames) = collecting_sink();
        let refused = stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                frames_body(
                    &assertion,
                    Some("target=t1"),
                    "88888888888888888888888888888888",
                ),
            ),
            sink,
        )
        .await;
        assert_eq!(refused, Some(EntryReply::refused("viewer_limit")));
        assert!(
            frames.lock().unwrap().is_empty(),
            "a refused stream sends no frames"
        );
        drop(held);
    }

    #[tokio::test]
    async fn frames_stream_without_a_resolvable_target_keeps_the_route_answer() {
        let (console, _dir) = console();
        let app = console.app();
        // No target named and no fixed target configured: the WS door would be list-only, and
        // the stream half has no hub to read, so the caller keeps the route's ordinary answer.
        assert!(
            frames_stream(&app, &json!({ "query": null }), caller_id().as_str())
                .await
                .is_none()
        );
        // An invalid target is refused by that same route answer, not turned into a hub read.
        assert!(frames_stream(
            &app,
            &json!({ "query": "target=a/b" }),
            caller_id().as_str()
        )
        .await
        .is_none());
    }
}

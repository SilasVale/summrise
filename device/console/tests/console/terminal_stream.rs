//! terminal streams and polling reads.

use crate::common::{
    aggregate_request, aggregate_token_for, answer, audit_lines, bearer, connected_device,
    next_json, open_events, post_json_bearer, raw_get, read_until, send, signing_key, tool_result,
    Fixture, TestServer,
};
use axum::http::StatusCode;
use futures_util::SinkExt;
use serde_json::json;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message as WsMessage;

/// The page subscribes once and each read's bytes arrive on that connection; the device sees the
/// same `terminal.read` it would have answered for a poll.
#[tokio::test]
async fn a_terminal_stream_pushes_each_read_down_one_connection() {
    let fixture = Fixture::new("terminal-stream-output");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x31)).await;
    let session = fixture.authenticate().await;

    let path = format!("/terminal/{device_id}/session-1/stream?from=7");
    let auth = bearer(&session);
    let stream = raw_get(&server, &path, &auth, "hello-stream");
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"]["params"]["name"], json!("terminal.read"));
        assert_eq!(frame["mcp"]["params"]["arguments"]["cursor"], json!(7));
        assert_eq!(
            frame["mcp"]["params"]["arguments"]["wait_ms"],
            json!(20_000)
        );
        answer(
            &mut device,
            &frame,
            tool_result(json!({ "data": "hello-stream", "cursor": 19, "alive": true })),
        )
        .await;
        // The stream reads again at once; leaving it parked is what a quiet session looks like.
        let _ = tokio::time::timeout(Duration::from_secs(2), next_json(&mut device)).await;
    };
    let (body, ()) = tokio::join!(stream, device_side);

    assert!(body.contains("event: output"), "{body}");
    assert!(body.contains("hello-stream"), "{body}");
    assert!(body.contains("\"cursor\":19"), "{body}");
}

/// A device from before `wait_ms` refuses the field once; the stream drops it and keeps going, and
/// a read with no wait is paced so the console does not spin against it.
#[tokio::test]
async fn a_stream_drops_wait_ms_for_a_device_that_refuses_it() {
    let fixture = Fixture::new("terminal-stream-nowait");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x32)).await;
    let session = fixture.authenticate().await;

    let path = format!("/terminal/{device_id}/session-1/stream");
    let auth = bearer(&session);
    let stream = raw_get(&server, &path, &auth, "after-the-refusal");
    let device_side = async {
        let first = next_json(&mut device).await;
        assert!(first["mcp"]["params"]["arguments"]["wait_ms"].is_number());
        device
            .send(WsMessage::Text(
                json!({
                    "id": first["id"].clone(),
                    "error": { "code": -32602, "message": "unknown field `wait_ms`" },
                })
                .to_string(),
            ))
            .await
            .expect("the refusal is sent");
        let second = next_json(&mut device).await;
        assert!(
            second["mcp"]["params"]["arguments"]["wait_ms"].is_null(),
            "a refusal must not be followed by the same field: {second}"
        );
        answer(
            &mut device,
            &second,
            tool_result(json!({ "data": "after-the-refusal", "cursor": 17, "alive": true })),
        )
        .await;
        let _ = tokio::time::timeout(Duration::from_secs(2), next_json(&mut device)).await;
    };
    let (body, ()) = tokio::join!(stream, device_side);

    assert!(body.contains("event: output"), "{body}");
    assert!(body.contains("after-the-refusal"), "{body}");
}

/// The session's end is a fact the stream carries, with the device's own exit facts.
#[tokio::test]
async fn a_stream_reports_the_end_of_a_session() {
    let fixture = Fixture::new("terminal-stream-end");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x33)).await;
    let session = fixture.authenticate().await;

    let path = format!("/terminal/{device_id}/session-1/stream");
    let auth = bearer(&session);
    let stream = raw_get(&server, &path, &auth, "event: end");
    let device_side = async {
        let frame = next_json(&mut device).await;
        answer(
            &mut device,
            &frame,
            tool_result(json!({ "data": "", "cursor": 3, "alive": false, "exit_code": 3 })),
        )
        .await;
    };
    let (body, ()) = tokio::join!(stream, device_side);

    assert!(body.contains("event: end"), "{body}");
    assert!(body.contains("\"exit_code\":3"), "{body}");
}

/// A refused read is the page's fault sentence, on the same connection.
#[tokio::test]
async fn a_stream_carries_a_refused_read_as_a_fault() {
    let fixture = Fixture::new("terminal-stream-fault");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x34)).await;
    let session = fixture.authenticate().await;

    let path = format!("/terminal/{device_id}/session-1/stream");
    let auth = bearer(&session);
    let stream = raw_get(&server, &path, &auth, "no such session");
    let device_side = async {
        let frame = next_json(&mut device).await;
        device
            .send(WsMessage::Text(
                json!({
                    "id": frame["id"].clone(),
                    "error": { "code": -32000, "message": "no such session" },
                })
                .to_string(),
            ))
            .await
            .expect("the refusal is sent");
    };
    let (body, ()) = tokio::join!(stream, device_side);

    assert!(body.contains("event: fault"), "{body}");
    assert!(body.contains("no such session"), "{body}");
}

/// The stream is an operator route: no session is no stream.
#[tokio::test]
async fn a_terminal_stream_needs_an_operator_session() {
    let fixture = Fixture::new("terminal-stream-auth");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token) = fixture.register(&signing_key(0x35)).await;

    let path = format!("/terminal/{device_id}/session-1/stream");
    let body = raw_get(&server, &path, "", "401").await;
    assert!(body.starts_with("HTTP/1.1 401"), "{body}");
}

/// A device that names the stream capability is followed, not polled: the console sends one
/// subscribe frame, the ack is the first read, and every later chunk arrives unprompted.
#[tokio::test]
async fn a_stream_follows_a_device_that_advertises_it() {
    let fixture = Fixture::new("terminal-stream-follow");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x36)).await;
    // The capability arrives in the host frame, the same way a new build announces it.
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop", "caps": ["terminal.stream"] } }).to_string(),
        ))
        .await
        .expect("the host frame is sent");
    tokio::task::yield_now().await;

    let session = fixture.authenticate().await;
    let path = format!("/terminal/{device_id}/session-1/stream?from=4");
    let auth = bearer(&session);
    let body = raw_get(&server, &path, &auth, "pushed-chunk");
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["subscribe"]["session_id"], json!("session-1"));
        assert_eq!(frame["subscribe"]["from"], json!(4));
        assert_eq!(frame["mcp"]["params"]["name"], json!("terminal.read"));
        assert_eq!(frame["mcp"]["params"]["arguments"]["cursor"], json!(4));
        let sub = frame["id"].clone();
        answer(
            &mut device,
            &frame,
            tool_result(json!({ "data": "hello-ack", "cursor": 9, "alive": true })),
        )
        .await;
        device
            .send(WsMessage::Text(
                json!({
                    "term": { "sub": sub, "data": "pushed-chunk", "cursor": 21, "alive": true }
                })
                .to_string(),
            ))
            .await
            .expect("the pushed frame is sent");
        // The client leaves after reading; the console's unsubscribe is the next thing it hears.
        let _ = tokio::time::timeout(Duration::from_secs(2), next_json(&mut device)).await;
    };
    let (body, ()) = tokio::join!(body, device_side);

    assert!(body.contains("event: output"), "{body}");
    assert!(body.contains("hello-ack"), "{body}");
    assert!(body.contains("pushed-chunk"), "{body}");
}

/// **A TOOL ANSWER IS NOT QUEUED BEHIND A LIVE STREAM.** With a terminal subscription open and
/// pushing, a read through `/mcp/all` is written and answered on the same device channel; the
/// console's pending map routes it by its own envelope id, so the client sees the read's answer
/// while the stream's bytes are still crossing the connection.
#[tokio::test]
async fn a_read_answer_resolves_while_a_terminal_stream_is_open() {
    let fixture = Fixture::new("terminal-stream-and-read");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x3d)).await;
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop", "caps": ["terminal.stream"] } }).to_string(),
        ))
        .await
        .expect("the host frame is sent");
    tokio::task::yield_now().await;

    let session = fixture.authenticate().await;
    let (_id, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&device_id),
        &["terminal.read"],
    )
    .await;
    let path = format!("/terminal/{device_id}/session-1/stream?from=4");
    let auth = bearer(&session);
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();

    let stream = raw_get(&server, &path, &auth, "stream-still-open");
    let device_side = async {
        // The stream's subscribe is the first frame; its ack is an empty, still-alive read.
        let subscribe = next_json(&mut device).await;
        assert_eq!(subscribe["subscribe"]["session_id"], json!("session-1"));
        let sub = subscribe["id"].clone();
        answer(
            &mut device,
            &subscribe,
            tool_result(json!({ "data": "", "cursor": 4, "alive": true })),
        )
        .await;
        device
            .send(WsMessage::Text(
                json!({
                    "term": { "sub": sub, "data": "stream-open", "cursor": 9, "alive": true }
                })
                .to_string(),
            ))
            .await
            .expect("the pushed frame is sent");
        // The read is a second request on the same channel; the stream stays open across it.
        let _ = ready_tx.send(());
        let read = next_json(&mut device).await;
        assert_eq!(read["mcp"]["params"]["name"], json!("terminal.read"));
        tokio::time::sleep(Duration::from_millis(100)).await;
        answer(
            &mut device,
            &read,
            json!({
                "jsonrpc": "2.0", "id": 13,
                "result": tool_result(json!({
                    "data": "answered-while-streaming", "cursor": 9, "alive": true
                })),
            }),
        )
        .await;
        // The final marker exists only if the subscription survived the interleaved tool exchange.
        device
            .send(WsMessage::Text(
                json!({
                    "term": { "sub": sub, "data": "stream-still-open", "cursor": 10, "alive": true }
                })
                .to_string(),
            ))
            .await
            .expect("the final pushed frame is sent");
    };
    let http = async {
        ready_rx
            .await
            .expect("the stream is subscribed before the read is sent");
        send(
            fixture.app(),
            aggregate_request(
                &token,
                json!({
                    "jsonrpc": "2.0", "id": 13, "method": "tools/call",
                    "params": {
                        "name": "terminal.read",
                        "arguments": {
                            "device": device_id,
                            "id": "session-1",
                            "cursor": 4,
                            "wait_ms": 1_000,
                        },
                    },
                }),
            ),
        )
        .await
    };
    let (stream_body, (), (status, body)) = tokio::join!(stream, device_side, http);

    assert_eq!(status, StatusCode::OK, "{body}");
    let text = body["result"]["content"][0]["text"]
        .as_str()
        .expect("the device's read text");
    assert!(text.contains("answered-while-streaming"), "{text}");
    assert!(stream_body.contains("stream-open"), "{stream_body}");
    assert!(stream_body.contains("stream-still-open"), "{stream_body}");
}

/// The subscription's ack for an up-to-date cursor is an empty, still-alive read. It is not the
/// stream's end: the output the device pushes next must arrive on the same connection.
#[tokio::test]
async fn a_stream_does_not_end_on_an_empty_ack() {
    let fixture = Fixture::new("terminal-stream-empty-ack");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x3c)).await;
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop", "caps": ["terminal.stream"] } }).to_string(),
        ))
        .await
        .expect("the host frame is sent");
    tokio::task::yield_now().await;

    let session = fixture.authenticate().await;
    let path = format!("/terminal/{device_id}/session-1/stream?from=4");
    let auth = bearer(&session);
    let stream = raw_get(&server, &path, &auth, "after-the-empty-ack");
    let device_side = async {
        let frame = next_json(&mut device).await;
        let sub = frame["id"].clone();
        answer(
            &mut device,
            &frame,
            tool_result(json!({ "data": "", "cursor": 4, "alive": true })),
        )
        .await;
        device
            .send(WsMessage::Text(
                json!({
                    "term": {
                        "sub": sub,
                        "data": "after-the-empty-ack",
                        "cursor": 22,
                        "alive": true,
                    }
                })
                .to_string(),
            ))
            .await
            .expect("the pushed frame is sent");
        // The client leaves after reading; the console's unsubscribe is the next thing it hears.
        let _ = tokio::time::timeout(Duration::from_secs(2), next_json(&mut device)).await;
    };
    let (body, ()) = tokio::join!(stream, device_side);

    assert!(
        body.contains("event: output"),
        "an empty ack must not end the stream: {body}"
    );
    assert!(body.contains("after-the-empty-ack"), "{body}");
}

/// An empty read that is still alive can also be pushed between two chunks: it is skipped, and the
/// second chunk still arrives.
#[tokio::test]
async fn a_stream_skips_an_empty_alive_frame_between_outputs() {
    let fixture = Fixture::new("terminal-stream-empty-middle");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x3d)).await;
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop", "caps": ["terminal.stream"] } }).to_string(),
        ))
        .await
        .expect("the host frame is sent");
    tokio::task::yield_now().await;

    let session = fixture.authenticate().await;
    let path = format!("/terminal/{device_id}/session-1/stream?from=0");
    let auth = bearer(&session);
    let stream = raw_get(&server, &path, &auth, "second-chunk");
    let device_side = async {
        let frame = next_json(&mut device).await;
        let sub = frame["id"].clone();
        answer(
            &mut device,
            &frame,
            tool_result(json!({ "data": "first-chunk", "cursor": 11, "alive": true })),
        )
        .await;
        for term in [
            json!({ "sub": sub.clone(), "data": "", "cursor": 11, "alive": true }),
            json!({ "sub": sub, "data": "second-chunk", "cursor": 23, "alive": true }),
        ] {
            device
                .send(WsMessage::Text(json!({ "term": term }).to_string()))
                .await
                .expect("the pushed frame is sent");
        }
        let _ = tokio::time::timeout(Duration::from_secs(2), next_json(&mut device)).await;
    };
    let (body, ()) = tokio::join!(stream, device_side);

    assert!(body.contains("first-chunk"), "{body}");
    assert!(
        body.contains("second-chunk"),
        "an empty alive frame must be skipped, not end the stream: {body}"
    );
}

/// A pushed `alive:false` frame is the session's end, with the device's exit facts.
#[tokio::test]
async fn a_pushed_end_frame_yields_end() {
    let fixture = Fixture::new("terminal-stream-pushed-end");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x3e)).await;
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop", "caps": ["terminal.stream"] } }).to_string(),
        ))
        .await
        .expect("the host frame is sent");
    tokio::task::yield_now().await;

    let session = fixture.authenticate().await;
    let path = format!("/terminal/{device_id}/session-1/stream?from=0");
    let auth = bearer(&session);
    let stream = raw_get(&server, &path, &auth, "event: end");
    let device_side = async {
        let frame = next_json(&mut device).await;
        let sub = frame["id"].clone();
        answer(
            &mut device,
            &frame,
            tool_result(json!({ "data": "", "cursor": 7, "alive": true })),
        )
        .await;
        device
            .send(WsMessage::Text(
                json!({
                    "term": {
                        "sub": sub,
                        "alive": false,
                        "cursor": 7,
                        "exit_code": 9,
                    }
                })
                .to_string(),
            ))
            .await
            .expect("the pushed end is sent");
        let _ = tokio::time::timeout(Duration::from_secs(2), next_json(&mut device)).await;
    };
    let (body, ()) = tokio::join!(stream, device_side);

    assert!(body.contains("event: end"), "{body}");
    assert!(body.contains("\"exit_code\":9"), "{body}");
}

/// A follow failure is a pushed `error` frame; the stream carries it as `fault`.
#[tokio::test]
async fn a_pushed_fault_frame_yields_fault() {
    let fixture = Fixture::new("terminal-stream-pushed-fault");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x3f)).await;
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop", "caps": ["terminal.stream"] } }).to_string(),
        ))
        .await
        .expect("the host frame is sent");
    tokio::task::yield_now().await;

    let session = fixture.authenticate().await;
    let path = format!("/terminal/{device_id}/session-1/stream?from=0");
    let auth = bearer(&session);
    let stream = raw_get(&server, &path, &auth, "the follow failed");
    let device_side = async {
        let frame = next_json(&mut device).await;
        let sub = frame["id"].clone();
        answer(
            &mut device,
            &frame,
            tool_result(json!({ "data": "", "cursor": 7, "alive": true })),
        )
        .await;
        device
            .send(WsMessage::Text(
                json!({
                    "term": { "sub": sub, "error": "the follow failed" }
                })
                .to_string(),
            ))
            .await
            .expect("the pushed fault is sent");
        let _ = tokio::time::timeout(Duration::from_secs(2), next_json(&mut device)).await;
    };
    let (body, ()) = tokio::join!(stream, device_side);

    assert!(body.contains("event: fault"), "{body}");
    assert!(body.contains("the follow failed"), "{body}");
}

/// Without the capability the console keeps the parked-read pump: the page cannot tell the
/// difference, and an old device never sees a frame it cannot parse.
#[tokio::test]
async fn a_stream_polls_a_device_that_does_not_advertise_it() {
    let fixture = Fixture::new("terminal-stream-polls");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x37)).await;
    let session = fixture.authenticate().await;

    let path = format!("/terminal/{device_id}/session-1/stream?from=0");
    let auth = bearer(&session);
    let body = raw_get(&server, &path, &auth, "polled-chunk");
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert!(
            frame["subscribe"].is_null(),
            "a device without the capability must not be sent a subscribe frame: {frame}"
        );
        assert_eq!(frame["mcp"]["params"]["name"], json!("terminal.read"));
        answer(
            &mut device,
            &frame,
            tool_result(json!({ "data": "polled-chunk", "cursor": 12, "alive": true })),
        )
        .await;
        let _ = tokio::time::timeout(Duration::from_secs(1), next_json(&mut device)).await;
    };
    let (body, ()) = tokio::join!(body, device_side);

    assert!(body.contains("event: output"), "{body}");
    assert!(body.contains("polled-chunk"), "{body}");
}

/// **A POLLING READ IS NOT THE RECORD.** The page's parked `terminal.read` is the console showing
/// the screen it already shows; it leaves no audit line and no live event. The same tool at a
/// person's action is recorded, which is the rule this pair pins from both sides.
#[tokio::test]
async fn a_polling_terminal_read_is_not_audited_and_does_not_reach_the_live_stream() {
    let fixture = Fixture::new("terminal-poll-not-audited");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x38)).await;
    let session = fixture.authenticate().await;

    let mut events = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut events, &mut seen, "event: snapshot").await;

    let path = format!("/terminal/{device_id}/session-1/stream?from=0");
    let auth = bearer(&session);
    let stream = raw_get(&server, &path, &auth, "quiet-read");
    let device_side = async {
        let frame = next_json(&mut device).await;
        answer(
            &mut device,
            &frame,
            tool_result(json!({ "data": "quiet-read", "cursor": 10, "alive": true })),
        )
        .await;
        let _ = tokio::time::timeout(Duration::from_secs(1), next_json(&mut device)).await;
    };
    let (body, ()) = tokio::join!(stream, device_side);
    assert!(body.contains("quiet-read"), "{body}");

    let mut live = String::new();
    read_for(&mut events, &mut live, Duration::from_millis(400)).await;
    assert!(
        !live.contains("terminal.read"),
        "a polling read must not publish a live event: {live}"
    );

    let lines = audit_lines(&fixture);
    assert!(
        lines
            .iter()
            .all(|line| line["tool"] != json!("terminal.read")),
        "a polling read must not write an audit line: {lines:?}"
    );
}

/// The other half of the pair: the same `terminal.read` from the UI — the operator route, no poll
/// marker — is the AI page's own call and is recorded on both the file and the stream.
#[tokio::test]
async fn the_same_terminal_read_from_the_ui_is_recorded() {
    let fixture = Fixture::new("terminal-ui-audited");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x39)).await;
    let session = fixture.authenticate().await;

    let mut events = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut events, &mut seen, "event: snapshot").await;

    let app = fixture.app();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &session,
                json!({
                    "device_id": device_id,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/call",
                        "params": { "name": "terminal.read", "arguments": { "id": "s-1", "cursor": 0 } },
                    },
                }),
            ),
        )
        .await
    });
    let frame = next_json(&mut device).await;
    answer(
        &mut device,
        &frame,
        tool_result(json!({ "data": "ui-read", "cursor": 6, "alive": true })),
    )
    .await;
    let (status, _) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK);

    read_until(&mut events, &mut seen, "\"tool\":\"terminal.read\"").await;
    assert!(
        seen.contains("\"tool\":\"terminal.read\""),
        "the UI's read reaches the live stream: {seen}"
    );

    let lines = audit_lines(&fixture);
    let line = lines
        .iter()
        .find(|line| line["tool"] == json!("terminal.read"))
        .expect("the UI's read is in the audit");
    assert_eq!(line["kind"], json!("mcp"), "{line}");
    assert_eq!(line["caller"], json!("console"), "{line}");
}

/// The page's automatic list read sends `poll: true`; that read is not the record either.
#[tokio::test]
async fn a_poll_marked_read_is_not_audited() {
    let fixture = Fixture::new("mcp-poll-success");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x3a)).await;
    let session = fixture.authenticate().await;

    let mut events = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut events, &mut seen, "event: snapshot").await;

    let app = fixture.app();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &session,
                json!({
                    "device_id": device_id,
                    "poll": true,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/call",
                        "params": { "name": "terminal.list", "arguments": {} },
                    },
                }),
            ),
        )
        .await
    });
    let frame = next_json(&mut device).await;
    answer(&mut device, &frame, tool_result(json!({ "content": [] }))).await;
    let (status, _) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK);

    let mut live = String::new();
    read_for(&mut events, &mut live, Duration::from_millis(400)).await;
    assert!(
        !live.contains("terminal.list"),
        "a polled read must not publish a live event: {live}"
    );
    let lines = audit_lines(&fixture);
    assert!(
        lines
            .iter()
            .all(|line| line["tool"] != json!("terminal.list")),
        "a polled read must not write an audit line: {lines:?}"
    );
}

/// A poll that cannot reach the device is a `poll` line: the machine's silence is not the AI's
/// failure and must not read as a refusal of its call. The line keeps the status and the reason.
#[tokio::test]
async fn a_failed_poll_is_a_poll_line_and_not_a_denial() {
    let fixture = Fixture::new("mcp-poll-failure");
    let (device_id, _token) = fixture.register(&signing_key(0x3b)).await;
    let session = fixture.authenticate().await;

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": device_id,
                "poll": true,
                "request": {
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": { "name": "terminal.read", "arguments": { "id": "s-1", "cursor": 0 } },
                },
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    let lines = audit_lines(&fixture);
    let line = lines.last().expect("the poll line");
    assert_eq!(line["kind"], json!("poll"), "{line}");
    assert_eq!(line["status"], json!(503), "{line}");
    assert_eq!(line["detail"], json!("device reconnecting"), "{line}");
    assert_eq!(line["tool"], json!("terminal.read"), "{line}");
    assert_eq!(line["caller"], json!("console"), "{line}");
}

/// Read whatever arrives for `window`, without waiting for a needle: the negative half of
/// [`read_until`], for proving a stream stayed quiet.
async fn read_for(socket: &mut tokio::net::TcpStream, seen: &mut String, window: Duration) {
    use tokio::io::AsyncReadExt;
    let mut chunk = [0u8; 4096];
    let deadline = tokio::time::Instant::now() + window;
    loop {
        match tokio::time::timeout_at(deadline, socket.read(&mut chunk)).await {
            Ok(Ok(0)) | Err(_) | Ok(Err(_)) => return,
            Ok(Ok(read)) => seen.push_str(&String::from_utf8_lossy(&chunk[..read])),
        }
    }
}

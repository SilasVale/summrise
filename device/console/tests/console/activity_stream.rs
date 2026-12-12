//! the live activity stream and screen captures.

use crate::common::{
    answer, answer_error, audit_lines, audit_text, connected_device, get, next_json, open_events,
    post_json_bearer, post_standard, read_until, read_until_after, register_fixture_device, send,
    send_bytes, signing_key, tool_result, tools_call_answer, Fixture, TestServer,
};
use axum::http::header;
use axum::http::StatusCode;
use futures_util::SinkExt;
use serde_json::json;
use serde_json::Value;
use tokio_tungstenite::tungstenite::Message as WsMessage;

/// One SSE event's JSON body by name: the last one in the buffer.
///
/// The stream carries `event: <name>\ndata: <json>\n\n`; a test that needs the started frame's id
/// parses the body rather than matching a field inside a buffer that also holds the snapshot.
fn last_event(seen: &str, name: &str) -> Value {
    // The stream carries an `id:` line between the event name and its data (S1). Older buffers in
    // this file predate it, so find the data line rather than assuming it directly follows.
    let marker = format!("event: {name}\n");
    let start = seen
        .rfind(&marker)
        .unwrap_or_else(|| panic!("the buffer holds a {name} event: {seen}"))
        + marker.len();
    let rest = &seen[start..];
    let data_at = rest
        .find("data: ")
        .unwrap_or_else(|| panic!("the {name} event carries data: {seen}"));
    let after = &rest[data_at + "data: ".len()..];
    let end = after.find('\n').unwrap_or(after.len());
    serde_json::from_str(&after[..end])
        .unwrap_or_else(|error| panic!("the {name} event's data is JSON: {error}: {seen}"))
}

/// The newest `evidence.shot` path in an SSE buffer, without pulling a JSON parser into a test that
/// only needs the one string.
fn last_shot(seen: &str) -> Option<String> {
    let marker = "\"shot\":\"";
    let start = seen.rfind(marker)? + marker.len();
    let rest = &seen[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_owned())
}

/// A 1×1 PNG, as the device's `screen.capture` answers: 68 bytes, valid chunks, a real signature.
const ONE_PIXEL_PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

/// The bytes behind [`ONE_PIXEL_PNG`], for byte-for-byte comparisons without a base64 dependency.
fn one_pixel_png() -> Vec<u8> {
    let text = "89504e470d0a1a0a0000000d4948445200000001000000010804000000b51c0c020000000b4944415478da6364f80f00010501012718e3660000000049454e44ae426082";
    (0..text.len())
        .step_by(2)
        .map(|index| {
            u8::from_str_radix(&text[index..index + 2], 16).expect("the fixture is lowercase hex")
        })
        .collect()
}

/// One successful `screen.capture` from the fake device: the real channel carries the JSON-RPC
/// envelope, whose `result` is the MCP content list.
fn screen_capture_result(id: u64) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "content": [{
                "type": "text",
                "text": json!({
                    "format": "png",
                    "data": ONE_PIXEL_PNG,
                    "width": 1,
                    "height": 1,
                }).to_string()
            }],
            "isError": false
        }
    })
}

#[tokio::test]
async fn the_activity_stream_opens_with_a_humanised_snapshot() {
    let fixture = Fixture::new("activity-snapshot");
    let server = TestServer::start(&fixture.console).await;
    let session = fixture.authenticate().await;
    fixture.enroll(&session).await;
    register_fixture_device(&fixture, &signing_key(0x51)).await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    assert!(seen.contains("event: snapshot"), "{seen}");
    assert!(
        seen.contains("A machine registered"),
        "the snapshot is sentences, not codes: {seen}"
    );
    assert!(seen.contains("\"sentence\""), "{seen}");
}

#[tokio::test]
async fn a_line_written_after_the_connection_arrives_live() {
    let fixture = Fixture::new("activity-live");
    let server = TestServer::start(&fixture.console).await;
    let session = fixture.authenticate().await;
    let device_id = register_fixture_device(&fixture, &signing_key(0x52)).await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;
    assert!(
        !seen.contains("Issued a grant"),
        "the grant is not written yet: {seen}"
    );

    fixture.create_grant(&session, &device_id, 60).await;
    read_until(&mut socket, &mut seen, "Issued a grant").await;

    assert!(seen.contains("event: activity"), "{seen}");
    assert!(seen.contains("Issued a grant"), "{seen}");
}

#[tokio::test]
async fn a_proxied_call_reaches_the_stream_as_a_sentence() {
    let fixture = Fixture::new("activity-call");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x53)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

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
                        "id": 3,
                        "method": "tools/call",
                        "params": { "name": "files.read", "arguments": { "path": "notes.txt" } },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    answer(&mut device, &frame, tool_result(json!({ "content": "hi" }))).await;
    let (status, _) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK);

    read_until(&mut socket, &mut seen, "Read `notes.txt`").await;
    assert!(seen.contains("Read `notes.txt`"), "{seen}");
    assert!(seen.contains("\"ok\":true"), "{seen}");
}

/// **THE LIVE EVENT CARRIES THE JOIN KEY.** The page's merge keeps the live copy of a row over the
/// audit line it replaces, so a live event without `trace` would erase the one value that joins the
/// row to the machine's journal exactly where the page reads first.
#[tokio::test]
async fn a_proxied_calls_live_event_carries_the_trace() {
    let fixture = Fixture::new("activity-call-trace");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x5f)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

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
                        "id": 21,
                        "method": "tools/call",
                        "params": { "name": "files.read", "arguments": { "path": "traced.txt" } },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    let sent_trace = frame["trace"]
        .as_str()
        .expect("the frame carries a trace")
        .to_owned();
    answer(&mut device, &frame, tool_result(json!({ "content": "hi" }))).await;
    let (status, _) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK);

    read_until(&mut socket, &mut seen, "traced.txt").await;
    let activity = last_event(&seen, "activity");
    let live_trace = activity["trace"]
        .as_str()
        .expect("the live copy of the row carries the trace");
    assert!(!live_trace.is_empty(), "{activity}");

    let lines = audit_lines(&fixture);
    let line = lines
        .iter()
        .rev()
        .find(|line| line["kind"] == json!("mcp"))
        .expect("the call's audit line");
    assert_eq!(
        line["trace"],
        json!(live_trace),
        "the live event and the line name the same exchange: {line}"
    );
    assert_eq!(
        live_trace, sent_trace,
        "and it is the trace the frame carried to the machine"
    );
}

/// **THE AUDIT LINE NAMES THE MACHINE'S OWN POSITION (round 9).** The device's answer frame carries
/// the outcome half's journal `seq` beside the JSON-RPC body; the console writes it on the audit line
/// and the live event, and the body the client received is unchanged. That sequence is what lets the
/// page read the machine's own row back instead of guessing from two clocks.
#[tokio::test]
async fn a_proxied_calls_line_carries_the_machines_sequence() {
    let fixture = Fixture::new("activity-call-machine-seq");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x61)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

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
                        "id": 31,
                        "method": "tools/call",
                        "params": { "name": "files.read", "arguments": { "path": "positioned.txt" } },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    // The real device puts this beside the body (`summrise-device`, console.rs), never inside it.
    let reply = json!({
        "id": frame["id"].clone(),
        "result": tools_call_answer(json!(31), "positioned", false),
        "journal_seq": 814,
    });
    device
        .send(WsMessage::Text(reply.to_string()))
        .await
        .expect("the device answers with its position");

    let (status, body) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.get("journal_seq").is_none(),
        "the client's body carries no Summrise field: {body}"
    );

    read_until(&mut socket, &mut seen, "814").await;
    let activity = last_event(&seen, "activity");
    assert_eq!(
        activity["machine_seq"],
        json!(814),
        "the live copy names the machine's position: {activity}"
    );

    let lines = audit_lines(&fixture);
    let line = lines
        .iter()
        .rev()
        .find(|line| line["kind"] == json!("mcp"))
        .expect("the call's audit line");
    assert_eq!(
        line["machine_seq"],
        json!(814),
        "the line names the machine's position: {line}"
    );
}

/// A call that is still waiting is announced before its answer, and the announcement is not a line
/// in the audit: the record holds finished calls, while the band is what says one is running.
#[tokio::test]
async fn a_held_call_is_announced_before_its_answer_and_never_audited() {
    let fixture = Fixture::new("activity-started");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x5a)).await;
    let session = fixture.authenticate().await;
    // The standard route is the AI client's: the started frame names `client`, not `console`.
    let grant = fixture.create_grant(&session, &device_id, 60).await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;
    let audited_before = audit_lines(&fixture).len();

    let request = json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "tools/call",
        "params": { "name": "files.read", "arguments": { "path": "held.txt" } },
    });
    let call_device = device_id.clone();
    let call_grant = grant.clone();
    let app = fixture.app();
    let call =
        tokio::spawn(
            async move { send(app, post_standard(&call_device, &call_grant, request)).await },
        );

    let frame = next_json(&mut device).await;
    read_until(&mut socket, &mut seen, "event: started").await;

    let started = last_event(&seen, "started");
    assert_eq!(started["caller"], json!("client"), "{started}");
    assert_eq!(started["started"]["device_id"], json!(device_id));
    assert_eq!(started["started"]["tool"], json!("files.read"));
    assert_eq!(started["started"]["at_ms"], json!(fixture.now_ms()));
    let call_id = started["started"]["id"]
        .as_str()
        .expect("the started frame names the call")
        .to_owned();
    assert!(!call_id.is_empty(), "{started}");
    assert!(
        !seen.contains("event: activity"),
        "the activity frame waits for the device's answer: {seen}"
    );

    // The announcement is a live frame, not an audit line: the file has not grown while the call is
    // held, and it never gains a `started` line.
    assert_eq!(
        audit_lines(&fixture).len(),
        audited_before,
        "the started frame must never be written to the audit"
    );

    answer(&mut device, &frame, tool_result(json!({ "content": "hi" }))).await;
    let (status, _) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK);

    read_until(&mut socket, &mut seen, "event: finished").await;
    let finished = last_event(&seen, "finished");
    assert_eq!(finished["finished"]["id"], json!(call_id));
    let activity_at = seen
        .find("event: activity")
        .unwrap_or_else(|| panic!("the answer is the activity frame: {seen}"));
    let finished_at = seen
        .rfind("event: finished")
        .unwrap_or_else(|| panic!("the clear follows the answer: {seen}"));
    assert!(
        activity_at < finished_at,
        "the finished frame follows the reply: {seen}"
    );

    let lines = audit_lines(&fixture);
    assert_eq!(lines.len(), audited_before + 1, "{lines:?}");
    let text = audit_text(&fixture);
    for word in ["started", "finished"] {
        assert!(
            !text.contains(word),
            "a {word} frame is live, never an audit line: {text}"
        );
    }
}

/// A `finished` frame that never arrives cannot leave a running call forever. The snapshot applies
/// the proxy's own ninety-second cut, so a reconnect cannot resurrect the entry either.
#[tokio::test]
async fn a_started_entry_older_than_the_cut_is_dropped() {
    let fixture = Fixture::new("activity-started-cut");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x5b)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    let call_device = device_id.clone();
    let call_session = session.clone();
    let app = fixture.app();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &call_session,
                json!({
                    "device_id": call_device,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 12,
                        "method": "tools/call",
                        "params": { "name": "files.read", "arguments": { "path": "held.txt" } },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    read_until(&mut socket, &mut seen, "event: started").await;
    let call_id = last_event(&seen, "started")["started"]["id"]
        .as_str()
        .expect("the started frame names the call")
        .to_owned();

    // A page that reconnects while the call is fresh sees it in the snapshot: the registry is the
    // in-flight call, not the audit file (which holds nothing until the answer).
    let mut fresh = open_events(&server, &session).await;
    let mut fresh_seen = String::new();
    read_until(&mut fresh, &mut fresh_seen, "event: snapshot").await;
    let snapshot = last_event(&fresh_seen, "snapshot");
    assert!(
        snapshot["running"]
            .as_array()
            .expect("the snapshot carries the calls still running")
            .iter()
            .any(|entry| entry["id"] == json!(call_id)),
        "a fresh page is told the call is running: {snapshot}"
    );

    // Past the proxy's cut a dropped `finished` may not leave the entry running forever.
    fixture.advance_ms(90_001);
    let mut stale = open_events(&server, &session).await;
    let mut stale_seen = String::new();
    read_until(&mut stale, &mut stale_seen, "event: snapshot").await;
    let snapshot = last_event(&stale_seen, "snapshot");
    assert_eq!(
        snapshot["running"],
        json!([]),
        "an entry older than the proxy's cut is dropped: {snapshot}"
    );

    answer(&mut device, &frame, tool_result(json!({ "content": "hi" }))).await;
    let (status, _) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn a_proxied_call_carries_its_evidence_to_the_stream() {
    let fixture = Fixture::new("activity-evidence");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x54)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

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
                        "id": 4,
                        "method": "tools/call",
                        "params": { "name": "files.read", "arguments": { "path": "notes.txt" } },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    answer(&mut device, &frame, tool_result(json!({ "content": "hi" }))).await;
    let (status, _) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK);

    // The row's proof rides on the event itself: the call's own arguments, bounded at proxy time and
    // never written to the audit file. The path the caller sent is what the row will open to.
    read_until(&mut socket, &mut seen, "\"evidence\"").await;
    assert!(seen.contains("\"evidence\""), "{seen}");
    assert!(
        seen.contains("\"evidence\":{\"path\":\"notes.txt\"}"),
        "the live event carries the arguments the caller sent: {seen}"
    );
}

/// A screen capture is evidence, not only a sentence: the row names a path, the same operator session
/// that reads the page can open it, and the bytes are the device's own PNG.
#[tokio::test]
async fn a_screen_capture_carries_a_shot_the_operator_can_open() {
    let fixture = Fixture::new("activity-shot");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x58)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    let from = seen.len();
    let app = fixture.app();
    let call_device = device_id.clone();
    let call_session = session.clone();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &call_session,
                json!({
                    "device_id": call_device,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 5,
                        "method": "tools/call",
                        "params": { "name": "screen.capture", "arguments": {} },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    assert_eq!(
        frame["mcp"]["params"]["name"],
        json!("screen.capture"),
        "{frame}"
    );
    answer(&mut device, &frame, screen_capture_result(5)).await;
    let (status, _) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK);

    read_until_after(&mut socket, &mut seen, "\"shot\"", from).await;
    let shot = last_shot(&seen).unwrap_or_else(|| panic!("the event carries a shot: {seen}"));
    let prefix = format!("/activity/shot/{device_id}/");
    assert!(shot.starts_with(&prefix), "{shot}");
    assert!(
        shot.len() > prefix.len(),
        "the path names an image id: {shot}"
    );
    assert!(
        seen.get(from..).is_some_and(
            |event| event.contains(&format!("\"captured_at_ms\":{}", fixture.now_ms()))
        ),
        "the event says when the frame was taken: {seen}"
    );

    // The operator's own session is the gate: with it, the exact bytes and a private, short cache.
    let (status, headers, bytes) = send_bytes(fixture.app(), get(&shot, Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("image/png")
    );
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("private, max-age=60")
    );
    assert_eq!(bytes, one_pixel_png(), "the served image is the device's");

    // Without a credential the route must not hand out the image at all.
    let (anonymous, _, _) = send_bytes(fixture.app(), get(&shot, None)).await;
    assert!(
        matches!(anonymous, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN),
        "an unauthenticated shot is refused, not a broken image: {anonymous}"
    );
}

/// Four frames per device is the bound, and the fifth capture evicts the first one's id. The evicted
/// id stays a 404 with a JSON error rather than a broken image.
#[tokio::test]
async fn five_screen_captures_keep_four_and_evict_the_first() {
    let fixture = Fixture::new("activity-shot-eviction");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x59)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    let mut shots = Vec::new();
    for capture in 0..5u64 {
        let from = seen.len();
        let app = fixture.app();
        let request = post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": &device_id,
                "request": {
                    "jsonrpc": "2.0",
                    "id": 10 + capture,
                    "method": "tools/call",
                    "params": { "name": "screen.capture", "arguments": {} },
                },
            }),
        );
        let call = tokio::spawn(async move { send(app, request).await });

        let frame = next_json(&mut device).await;
        answer(&mut device, &frame, screen_capture_result(10 + capture)).await;
        let (status, _) = call.await.expect("the call finished");
        assert_eq!(status, StatusCode::OK);

        read_until_after(&mut socket, &mut seen, "\"shot\"", from).await;
        shots.push(last_shot(&seen).unwrap_or_else(|| panic!("capture {capture}: {seen}")));
    }
    assert_eq!(shots.len(), 5);

    let (evicted, body) = send(fixture.app(), get(&shots[0], Some(&session))).await;
    assert_eq!(
        evicted,
        StatusCode::NOT_FOUND,
        "the first frame was evicted"
    );
    assert!(
        body.get("error").and_then(Value::as_str).is_some(),
        "an evicted id is a JSON error, never a broken image: {body}"
    );
    for shot in &shots[1..] {
        let (status, _, bytes) = send_bytes(fixture.app(), get(shot, Some(&session))).await;
        assert_eq!(status, StatusCode::OK, "{shot}");
        assert_eq!(bytes, one_pixel_png(), "{shot}");
    }
}

/// A device refusal is HTTP 200 with a JSON-RPC error body, so the status alone would make a refused
/// call look green. The live event carries the device's own reason and says it was not a success.
#[tokio::test]
async fn a_device_refusal_reaches_the_stream_as_a_failure_with_its_reason() {
    let fixture = Fixture::new("activity-refusal");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x57)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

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
                        "id": 8,
                        "method": "tools/call",
                        "params": { "name": "files.read", "arguments": { "path": "notes.txt" } },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    answer_error(
        &mut device,
        &frame,
        json!({
            "jsonrpc": "2.0",
            "id": 8,
            "error": { "code": -32001, "message": "tool not permitted by grant" }
        }),
    )
    .await;
    let (status, _) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK, "a JSON-RPC error stays HTTP 200");

    read_until(&mut socket, &mut seen, "\"ok\":false").await;
    assert!(
        seen.contains("\"ok\":false"),
        "the refusal is a failure: {seen}"
    );
    assert!(
        seen.contains("not permitted"),
        "the device's own reason reaches the page: {seen}"
    );
    assert!(
        seen.contains("\"live\":true"),
        "a proxied call is a live event, not an audit row: {seen}"
    );
}

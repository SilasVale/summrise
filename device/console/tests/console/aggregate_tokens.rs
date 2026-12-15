//! aggregate tokens and the aggregate MCP door.

use crate::common::{
    aggregate_request, aggregate_token_for, answer, audit_lines, audit_text, connected_device,
    connected_device_named, next_json, open_channel, ping_request, post_json_bearer, post_token,
    present_device, send, send_with_headers, signing_key, tool_result, Fixture, TestServer,
};
use axum::body::Body;
use axum::http::header;
use axum::http::Request;
use axum::http::StatusCode;
use futures_util::StreamExt;
use serde_json::json;
use serde_json::Value;
use sha2::Digest;
use sha2::Sha256;
use std::fs;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message as WsMessage;

// ---- permanent API tokens -------------------------------------------------------------------------

/// The create response is the only plaintext; the list and the audit never carry it, and the file
/// keeps only its hash.
#[tokio::test]
async fn an_aggregate_token_with_one_device_lists_tools_with_an_optional_device() {
    let fixture = Fixture::new("aggregate-list");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _device_token, mut device) =
        present_device(&fixture, &server, &signing_key(0xa7)).await;
    let session = fixture.authenticate().await;
    let (_id, token) = aggregate_token_for(&fixture, &session, &[device_id], &["files.read"]).await;

    let http = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"]["method"], json!("tools/list"));
        answer(
            &mut device,
            &frame,
            json!({"jsonrpc": "2.0", "id": 1, "result": {"tools": [{
                "name": "files.read",
                "inputSchema": {"type": "object", "properties": {}, "required": []}
            }]}}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);

    assert_eq!(status, StatusCode::OK, "{body}");
    let tool = &body["result"]["tools"][0];
    assert_eq!(tool["name"], "files.read");
    let description = tool["inputSchema"]["properties"]["device"]["description"]
        .as_str()
        .expect("the device argument is described");
    assert!(description.contains("defaults"), "{description}");
    assert!(
        !tool["inputSchema"]["required"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "device"),
        "one device is filled in, so the schema must not demand it: {tool}"
    );
}

#[tokio::test]
async fn an_aggregate_call_reaches_the_named_device_and_audits_it() {
    let fixture = Fixture::new("aggregate-call");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, _da) = connected_device(&fixture, &server, &signing_key(0xa8)).await;
    let (b, _tb, mut db) = connected_device(&fixture, &server, &signing_key(0xa9)).await;
    let session = fixture.authenticate().await;
    let (token_id, token) =
        aggregate_token_for(&fixture, &session, &[a.clone(), b.clone()], &["files.read"]).await;

    let http = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "C:\\x", "device": b.clone()}}
            }),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut db).await;
        assert!(frame["mcp"]["params"]["arguments"].get("device").is_none());
        assert_eq!(frame["mcp"]["params"]["arguments"]["path"], json!("C:\\x"));
        answer(
            &mut db,
            &frame,
            json!({"jsonrpc": "2.0", "id": 2, "result": {"content": [{"type": "text", "text": "ok"}]}}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);

    assert_eq!(status, StatusCode::OK, "{body}");
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("mcp")
            && line["device_id"] == json!(b)
            && line["token_id"] == json!(token_id)),
        "{audit:?}"
    );
}

/// A token that reaches one device is a fleet token with one answer: a call that omits `device`
/// reaches it, and the audit names it.
#[tokio::test]
async fn an_aggregate_call_without_a_device_reaches_the_only_one_in_scope() {
    let fixture = Fixture::new("aggregate-default-one");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xc4)).await;
    let session = fixture.authenticate().await;
    let (token_id, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;

    let http = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 4, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "C:\\x"}}
            }),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut da).await;
        assert_eq!(frame["mcp"]["params"]["arguments"]["path"], json!("C:\\x"));
        assert!(frame["mcp"]["params"]["arguments"].get("device").is_none());
        answer(
            &mut da,
            &frame,
            json!({"jsonrpc": "2.0", "id": 4, "result": {"content": [{"type": "text", "text": "ok"}]}}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);

    assert_eq!(status, StatusCode::OK, "{body}");
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("mcp")
            && line["device_id"] == json!(a)
            && line["token_id"] == json!(token_id)),
        "{audit:?}"
    );
}

/// Several devices are several answers: the console refuses rather than guessing, and the refusal
/// names every candidate so the caller can pick one.
#[tokio::test]
async fn an_aggregate_call_without_a_device_is_refused_when_several_are_in_scope() {
    let fixture = Fixture::new("aggregate-default-many");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, _da) = connected_device(&fixture, &server, &signing_key(0xc5)).await;
    let (b, _tb, _db) = connected_device(&fixture, &server, &signing_key(0xc6)).await;
    let session = fixture.authenticate().await;
    let (token_id, token) =
        aggregate_token_for(&fixture, &session, &[a.clone(), b.clone()], &["files.read"]).await;

    let (status, body) = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 5, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "C:\\x"}}
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"]["code"], json!(-32602), "{body}");
    let message = body["error"]["message"].as_str().expect("a reason");
    assert!(message.contains(&a), "{message}");
    assert!(message.contains(&b), "{message}");
    assert!(message.contains("params.arguments.device"), "{message}");
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("denied")
            && line["detail"] == json!("missing_device")
            && line["token_id"] == json!(token_id)),
        "{audit:?}"
    );
}

/// **A REGISTERED DEVICE OUTSIDE THE TOKEN IS STILL OUTSIDE THE TOKEN.** The second device is
/// registered (so it is in the console's fleet, not a typo) but the token names only the first:
/// the call is the scope refusal, not a 404, and the in-scope device is not reached either.
#[tokio::test]
async fn an_aggregate_call_to_a_second_registered_device_outside_the_scope_is_forbidden() {
    let fixture = Fixture::new("aggregate-second-out-of-scope");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xd2)).await;
    let (b, _tb) = fixture.register(&signing_key(0xd3)).await;
    let session = fixture.authenticate().await;
    let (token_id, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;

    let (status, body) = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 21, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "C:\\x", "device": b.clone()}}
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], json!(-32001), "{body}");
    let message = body["error"]["message"].as_str().expect("a reason");
    assert!(message.contains("not permitted by this token"), "{message}");
    assert_eq!(body["error"]["data"]["device"], json!(b));
    assert!(
        tokio::time::timeout(Duration::from_millis(250), next_json(&mut da))
            .await
            .is_err(),
        "the in-scope device must not be reached by a call that named another"
    );
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("denied")
            && line["device_id"] == json!(b)
            && line["detail"] == json!("device_not_permitted")
            && line["token_id"] == json!(token_id)),
        "{audit:?}"
    );
}

/// **A MALFORMED `device` IS THE INVALID-PARAMS REFUSAL, NOT A DEFAULT.** An empty string and a
/// number are present-but-not-a-device-name: the console refuses them with the same -32602 it has
/// always used, and never falls back to the only device in scope.
#[tokio::test]
async fn an_aggregate_call_with_a_malformed_device_argument_is_refused() {
    let fixture = Fixture::new("aggregate-malformed-device");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xd4)).await;
    let session = fixture.authenticate().await;
    let (token_id, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;

    for (id, device) in [(22, json!("")), (23, json!(7))] {
        let (status, body) = send(
            fixture.app(),
            aggregate_request(
                &token,
                json!({
                    "jsonrpc": "2.0", "id": id, "method": "tools/call",
                    "params": {"name": "files.read", "arguments": {"path": "C:\\x", "device": device}}
                }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["error"]["code"], json!(-32602), "{body}");
        let message = body["error"]["message"].as_str().expect("a reason");
        assert!(
            message.contains("requires params.arguments.device"),
            "{message}"
        );
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(250), next_json(&mut da))
            .await
            .is_err(),
        "a malformed device argument is never replaced by the only device in scope"
    );
    let audit = audit_lines(&fixture);
    assert_eq!(
        audit
            .iter()
            .filter(|line| line["kind"] == json!("denied")
                && line["detail"] == json!("missing_device")
                && line["token_id"] == json!(token_id))
            .count(),
        2,
        "{audit:?}"
    );
}

/// **`arguments: null` IS AN OMITTED `arguments`.** JSON null is how some clients spell "no
/// arguments": it defaults to the only device in scope, and the forwarded request keeps the null
/// the caller sent (the console removes only a `device` it found).
#[tokio::test]
async fn an_aggregate_call_with_null_arguments_defaults_to_the_only_device() {
    let fixture = Fixture::new("aggregate-null-arguments");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xd5)).await;
    let session = fixture.authenticate().await;
    let (token_id, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;

    let http = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 24, "method": "tools/call",
                "params": {"name": "files.read", "arguments": null}
            }),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut da).await;
        assert!(frame["mcp"]["params"]["arguments"].is_null(), "{frame}");
        answer(
            &mut da,
            &frame,
            json!({"jsonrpc": "2.0", "id": 24, "result": {"content": [{"type": "text", "text": "ok"}]}}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);

    assert_eq!(status, StatusCode::OK, "{body}");
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("mcp")
            && line["device_id"] == json!(a)
            && line["token_id"] == json!(token_id)),
        "{audit:?}"
    );
}

/// **THE DEFAULT IS THE REGISTERED COUNT, NOT THE TOKEN'S LIST LENGTH.** A token that names two
/// devices, only one of which is registered here, is the one-device case: omission reaches A.
/// No HTTP route can leave that state behind (creation validates every id and removal revokes the
/// token: `an_aggregate_token_validates_every_device_in_its_scope`,
/// `removing_a_device_revokes_the_aggregate_tokens_that_list_it`), so the second row is retired on
/// disk between restarts, exactly as an external registry edit would.
#[tokio::test]
async fn an_aggregate_call_defaults_to_the_only_registered_of_two_allowed_devices() {
    let mut fixture = Fixture::new("aggregate-allowed-two-registered-one");
    let session = fixture.authenticate().await;
    let (a, ta) = fixture.register(&signing_key(0xd6)).await;
    let (b, _tb) = fixture.register(&signing_key(0xd7)).await;
    let (token_id, token) =
        aggregate_token_for(&fixture, &session, &[a.clone(), b.clone()], &["files.read"]).await;

    let path = fixture.config.data.join("devices.json");
    let rows: Vec<Value> =
        serde_json::from_slice(&fs::read(&path).expect("the registry is readable"))
            .expect("the registry is JSON");
    let kept: Vec<Value> = rows
        .into_iter()
        .filter(|row| row["id"] != json!(b))
        .collect();
    assert_eq!(kept.len(), 1, "one device row is retired");
    fs::write(
        &path,
        serde_json::to_vec(&kept).expect("the registry serializes"),
    )
    .expect("the registry is writable");
    let restarted = fixture.restart();
    fixture.console = restarted;

    let server = TestServer::start(&fixture.console).await;
    let mut device = open_channel(&server, &a, &ta)
        .await
        .expect("the device channel");
    tokio::task::yield_now().await;
    let first = tokio::time::timeout(Duration::from_secs(2), device.next())
        .await
        .expect("the channel subscribes to the journal")
        .expect("the socket stays open")
        .expect("a websocket message");
    assert!(
        matches!(&first, WsMessage::Text(text) if text.as_str().contains("\"events\"")),
        "the first frame is the journal subscription: {first:?}"
    );

    let http = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 25, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "C:\\x"}}
            }),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"]["params"]["arguments"]["path"], json!("C:\\x"));
        answer(
            &mut device,
            &frame,
            json!({"jsonrpc": "2.0", "id": 25, "result": {"content": [{"type": "text", "text": "ok"}]}}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);

    assert_eq!(status, StatusCode::OK, "{body}");
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("mcp")
            && line["device_id"] == json!(a)
            && line["token_id"] == json!(token_id)),
        "{audit:?}"
    );
}

/// **A READ'S WAIT IS THE CLIENT'S WAIT.** A `terminal.read` long poll with a legal `wait_ms` must
/// not be cut by the console's general `/mcp` bound: the device spends its own wait and the client
/// sees that answer. The fixture's general bound is 300 ms, well under the 1.5 s wait this call
/// asks for, so the general bound is what would answer if the read were not given its own.
#[tokio::test]
async fn a_read_long_poll_waits_past_the_general_bound_for_its_wait_ms() {
    let fixture = Fixture::with_timeout("aggregate-read-wait", Duration::from_millis(300));
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _device_token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb2)).await;
    let session = fixture.authenticate().await;
    let (_id, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&device_id),
        &["terminal.read"],
    )
    .await;

    let started = std::time::Instant::now();
    let http = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 12, "method": "tools/call",
                "params": {
                    "name": "terminal.read",
                    "arguments": {
                        "device": device_id,
                        "id": "session-1",
                        "cursor": 4,
                        "wait_ms": 1_500,
                    },
                },
            }),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"]["params"]["name"], json!("terminal.read"));
        assert_eq!(frame["mcp"]["params"]["arguments"]["wait_ms"], json!(1_500));
        // The device spends part of its legal wait, then answers.
        tokio::time::sleep(Duration::from_millis(700)).await;
        answer(
            &mut device,
            &frame,
            json!({
                "jsonrpc": "2.0", "id": 12,
                "result": tool_result(json!({
                    "data": "answered-after-its-wait", "cursor": 9, "alive": true
                })),
            }),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);

    assert_eq!(status, StatusCode::OK, "{body}");
    let text = body["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("the device's read text: {body}"));
    assert!(text.contains("answered-after-its-wait"), "{text}");
    assert!(
        started.elapsed() >= Duration::from_millis(600),
        "the console answered before the device's wait ended: {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn an_aggregate_call_resolves_a_unique_name_and_strips_it() {
    let fixture = Fixture::new("aggregate-name");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, _da) = connected_device(&fixture, &server, &signing_key(0xae)).await;
    let (b, _tb, mut db) =
        connected_device_named(&fixture, &server, &signing_key(0xaf), "bench").await;
    let session = fixture.authenticate().await;
    let (token_id, token) =
        aggregate_token_for(&fixture, &session, &[a, b.clone()], &["files.read"]).await;

    let http = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "C:\\x", "device": "bench"}}
            }),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut db).await;
        assert!(frame["mcp"]["params"]["arguments"].get("device").is_none());
        assert_eq!(frame["mcp"]["params"]["arguments"]["path"], json!("C:\\x"));
        answer(
            &mut db,
            &frame,
            json!({"jsonrpc": "2.0", "id": 2, "result": {"content": [{"type": "text", "text": "ok"}]}}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);

    assert_eq!(status, StatusCode::OK, "{body}");
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("mcp")
            && line["device_id"] == json!(b)
            && line["token_id"] == json!(token_id)),
        "{audit:?}"
    );
}

#[tokio::test]
async fn an_out_of_scope_name_is_audited_as_requested() {
    let fixture = Fixture::new("aggregate-name-scope");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, _da) = connected_device(&fixture, &server, &signing_key(0xb0)).await;
    let (c, _tc, _dc) =
        connected_device_named(&fixture, &server, &signing_key(0xb1), "attic").await;
    let session = fixture.authenticate().await;
    let (token_id, token) = aggregate_token_for(&fixture, &session, &[a], &["files.read"]).await;

    let (status, body) = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "C:\\x", "device": "attic"}}
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], json!(-32001));
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("denied")
            && line["device_id"] == json!("attic")
            && line["detail"] == json!("device_not_permitted")
            && line["token_id"] == json!(token_id)),
        "{audit:?}"
    );
}

#[tokio::test]
async fn an_ambiguous_name_is_refused_with_the_scope_error_and_audited_as_requested() {
    let fixture = Fixture::new("aggregate-name-ambiguous");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, _da) =
        connected_device_named(&fixture, &server, &signing_key(0xb2), "bench").await;
    let (b, _tb, _db) =
        connected_device_named(&fixture, &server, &signing_key(0xb3), "bench").await;
    let session = fixture.authenticate().await;
    let (token_id, token) = aggregate_token_for(&fixture, &session, &[a, b], &["files.read"]).await;

    let (status, body) = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 4, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "C:\\x", "device": "bench"}}
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], json!(-32001));
    let message = body["error"]["message"].as_str().expect("a reason");
    assert!(
        message.contains("ambiguous") && message.contains("use the machine id"),
        "an ambiguous name says how to disambiguate: {message}"
    );
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("denied")
            && line["device_id"] == json!("bench")
            && line["detail"] == json!("device_not_permitted")
            && line["token_id"] == json!(token_id)),
        "{audit:?}"
    );
}

#[tokio::test]
async fn an_aggregate_token_cannot_reach_another_device() {
    let fixture = Fixture::new("aggregate-scope");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, _da) = connected_device(&fixture, &server, &signing_key(0xaa)).await;
    let (b, _tb, _db) = connected_device(&fixture, &server, &signing_key(0xab)).await;
    let (c, _tc, _dc) = connected_device(&fixture, &server, &signing_key(0xac)).await;
    let session = fixture.authenticate().await;
    let (token_id, token) = aggregate_token_for(&fixture, &session, &[a, b], &["files.read"]).await;

    let (status, body) = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "C:\\x", "device": c.clone()}}
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], json!(-32001));
    let message = body["error"]["message"].as_str().expect("a reason");
    assert!(message.contains("not permitted by this token"), "{message}");
    assert!(message.contains("not in the token's fleet"), "{message}");
    assert!(message.contains("Mint a token"), "{message}");
    assert_eq!(body["error"]["data"]["device"], json!(c));
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("denied")
            && line["device_id"] == json!(c)
            && line["detail"] == json!("device_not_permitted")
            && line["token_id"] == json!(token_id)),
        "{audit:?}"
    );
}

#[tokio::test]
async fn a_device_token_is_refused_on_the_aggregate_route() {
    let fixture = Fixture::new("aggregate-device-token");
    let session = fixture.authenticate().await;
    let (device_id, _) = fixture.register(&signing_key(0xad)).await;
    let (_, created) = fixture
        .create_token(&session, &device_id, "one", &["files.read"], false)
        .await;
    let token = created["token"].as_str().expect("the secret").to_owned();

    let (status, headers, body) = send_with_headers(
        fixture.app(),
        aggregate_request(&token, json!({"jsonrpc": "2.0", "id": 4, "method": "ping"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"], json!("unauthorized"));
    assert_eq!(
        headers
            .get(header::WWW_AUTHENTICATE)
            .and_then(|value| value.to_str().ok()),
        Some("Bearer realm=\"summrise-console\", error=\"invalid_token\""),
        "a live token at the wrong door is still a bearer challenge"
    );
    let door = format!("/mcp/{}…", &device_id[..12]);
    let message = body["message"]
        .as_str()
        .expect("a live token's refusal names the door it opens");
    assert!(
        message.contains(&door),
        "the 401 named {message:?}, not the device door {door:?}"
    );
    assert!(
        message.contains("/mcp/all takes a fleet token"),
        "the 401 did not name the fleet door that accepts a fleet token: {message:?}"
    );

    let (status, body) = send(
        fixture.app(),
        post_token(&device_id, &token, ping_request()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the same token still opens its own door: {body}"
    );
}

#[tokio::test]
async fn an_aggregate_token_is_refused_on_a_device_route() {
    let fixture = Fixture::new("aggregate-on-device");
    let session = fixture.authenticate().await;
    let (device_id, _) = fixture.register(&signing_key(0xae)).await;
    let (_id, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&device_id),
        &["files.read"],
    )
    .await;

    let (status, headers, body) = send_with_headers(
        fixture.app(),
        post_token(
            &device_id,
            &token,
            json!({"jsonrpc": "2.0", "id": 5, "method": "ping"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"], json!("unauthorized"));
    assert_eq!(
        headers
            .get(header::WWW_AUTHENTICATE)
            .and_then(|value| value.to_str().ok()),
        Some("Bearer realm=\"summrise-console\", error=\"invalid_token\"")
    );
    let message = body["message"]
        .as_str()
        .expect("a live token's refusal names the door it opens");
    assert!(
        message.contains("this token is for /mcp/all"),
        "the 401 did not name the fleet door the token opens: {message:?}"
    );
    assert!(
        message.contains("device endpoint takes a device token"),
        "the 401 did not say what this endpoint takes: {message:?}"
    );

    let (status, body) = send(fixture.app(), aggregate_request(&token, ping_request())).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the same token still opens the fleet door: {body}"
    );
}

#[tokio::test]
async fn an_empty_aggregate_list_is_a_retryable_503() {
    let fixture = Fixture::new("aggregate-offline");
    let session = fixture.authenticate().await;
    let (device_id, _) = fixture.register(&signing_key(0xaf)).await;
    let (_id, token) = aggregate_token_for(&fixture, &session, &[device_id], &["files.read"]).await;

    let (status, _) = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({"jsonrpc": "2.0", "id": 6, "method": "tools/list"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn an_aggregate_token_initializes_without_a_device() {
    let fixture = Fixture::new("aggregate-initialize");
    let session = fixture.authenticate().await;
    let (device_id, _) = fixture.register(&signing_key(0xb1)).await;
    let (_id, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&device_id),
        &["files.read"],
    )
    .await;

    let (status, body) = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({"jsonrpc": "2.0", "id": 7, "method": "initialize", "params": {}}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["result"]["serverInfo"]["name"],
        json!("summrise-console")
    );
    assert!(body["result"]["instructions"]
        .as_str()
        .unwrap()
        .contains(&device_id));
}


//! the device channel and MCP round trips over it.

use crate::common::{
    answer, answer_error, audit_lines, audit_text, connected_device, decode_signature, delete,
    denial_lines, frame_arguments, frame_tool, get, http_status, next_json, next_message,
    open_channel, pinned_device, post_json, post_json_bearer, post_token, send, send_with_headers,
    signing_key, Fixture, TestServer, GRANT_SEED, START_MS,
};
use axum::http::header;
use axum::http::StatusCode;
use ed25519_dalek::SigningKey;
use futures_util::SinkExt;
use futures_util::StreamExt;
use serde_json::json;
use std::time::Duration;
use tokio_tungstenite::tungstenite;
use tokio_tungstenite::tungstenite::Message as WsMessage;

#[tokio::test]
async fn an_unregistered_device_cannot_open_a_channel() {
    let fixture = Fixture::new("channel-unregistered");
    let server = TestServer::start(&fixture.console).await;

    let error = open_channel(&server, &"ab".repeat(32), &"cd".repeat(32))
        .await
        .expect_err("an unregistered device is refused");

    assert_eq!(http_status(&error), Some(401));
}

#[tokio::test]
async fn a_channel_requires_the_device_token() {
    let fixture = Fixture::new("channel-token");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token) = fixture.register(&signing_key(0x90)).await;

    let wrong = open_channel(&server, &device_id, &"cd".repeat(32)).await;
    let error = wrong.expect_err("a wrong token is refused");
    assert_eq!(http_status(&error), Some(401));

    let (other_id, other_token) = fixture.register(&signing_key(0x99)).await;
    let foreign = open_channel(&server, &other_id, &token).await;
    let error = foreign.expect_err("a token only opens its own device's channel");
    assert_eq!(http_status(&error), Some(401));

    open_channel(&server, &device_id, &token)
        .await
        .expect("the issued token opens the channel");
    open_channel(&server, &other_id, &other_token)
        .await
        .expect("each device has its own token");
}

#[tokio::test]
async fn a_second_channel_replaces_the_first() {
    let fixture = Fixture::new("channel-replace");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token) = fixture.register(&signing_key(0x91)).await;

    let mut first = open_channel(&server, &device_id, &token)
        .await
        .expect("the first channel");
    let _second = open_channel(&server, &device_id, &token)
        .await
        .expect("the second channel");

    match next_message(&mut first).await {
        WsMessage::Close(Some(frame)) => {
            assert_eq!(
                frame.code,
                tungstenite::protocol::frame::coding::CloseCode::Again
            );
            assert_eq!(frame.reason, "replaced by a new channel");
        }
        other => panic!("the replaced channel must be closed with a reason, got {other:?}"),
    }
}

/// A frame the device received may already have executed, even when the operator revokes it
/// before its answer. Drive the actual WebSocket producer and the normal HTTP failure mapper.
#[tokio::test]
async fn revoking_an_accepted_run_preserves_an_unknown_http_outcome() {
    let fixture = Fixture::new("revoke-accepted-run");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x92)).await;
    let session = fixture.authenticate().await;
    let proxy = send_with_headers(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": device_id,
                "request": { "jsonrpc": "2.0", "id": 73, "method": "tools/call",
                    "params": { "name": "runs.exec", "arguments": { "command": "stub-only" } } },
            }),
        ),
    );
    let revoke_after_receipt = async {
        // Reading the complete run frame proves more than an outbound queue insertion.
        // This fake device does not execute it and deliberately sends no answer.
        let frame = next_json(&mut device).await;
        assert_eq!(frame_tool(&frame), Some("runs.exec"), "{frame}");
        assert_eq!(frame_arguments(&frame)["command"], json!("stub-only"));
        let (status, body) = send(
            fixture.app(),
            delete(&format!("/fleet/{device_id}"), Some(&session)),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    };
    let ((status, headers, body), ()) = tokio::join!(proxy, revoke_after_receipt);
    assert!(
        body.get("delivery").is_none(),
        "the device received this run; revocation cannot certify not_sent: {status} {body}"
    );
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert_eq!(body["error"], json!("device disconnected"));
    assert!(!headers.contains_key(header::RETRY_AFTER));
    assert!(body.get("retry_after_ms").is_none());
}

#[tokio::test]
async fn a_device_channel_carries_an_mcp_round_trip() {
    let fixture = Fixture::new("mcp-round-trip");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token) = fixture.register(&signing_key(0x92)).await;
    let mut device = open_channel(&server, &device_id, &token)
        .await
        .expect("the device channel");
    // Let the upgrade callback register the channel before the proxy looks for it.
    tokio::task::yield_now().await;

    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;
    let request = json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/list" });
    let response = json!({ "jsonrpc": "2.0", "id": 7, "result": { "tools": [] } });

    let proxy = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({ "device_id": device_id, "grant": grant, "request": request }),
        ),
    );
    let device_side = async {
        // An answer nobody asked for is logged and dropped; it must not be mistaken for the reply.
        device
            .send(WsMessage::Text(
                json!({ "id": 999_999, "result": { "stray": true } }).to_string(),
            ))
            .await
            .expect("the stray frame is sent");
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], request);
        answer(&mut device, &frame, response.clone()).await;
    };

    let ((status, body), ()) = tokio::join!(proxy, device_side);

    assert_eq!(status, StatusCode::OK, "mcp: {body}");
    assert_eq!(body, response);
}

#[tokio::test]
async fn a_read_only_grant_refuses_a_destructive_tool_call() {
    let fixture = Fixture::new("mcp-tool-denied");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xc1)).await;
    let session = fixture.authenticate().await;
    // The grant permits files.read only.
    let grant = fixture.create_grant(&session, &device_id, 60).await;
    let request = json!({
        "jsonrpc": "2.0",
        "id": 9,
        "method": "tools/call",
        "params": {
            "name": "files.write",
            "arguments": { "path": "denied-body-marker-3f1a" },
        },
    });

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({ "device_id": device_id, "grant": grant, "request": request }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN, "refusal: {body}");
    assert_eq!(body["jsonrpc"], json!("2.0"));
    assert_eq!(body["id"], json!(9), "the JSON-RPC id is echoed");
    assert_eq!(
        body["error"]["code"],
        json!(-32001),
        "an authorization refusal is a JSON-RPC server error"
    );
    assert!(
        body["error"]["message"]
            .as_str()
            .expect("an error message")
            .contains("not permitted"),
        "the message names the refusal: {body}"
    );

    assert!(
        tokio::time::timeout(Duration::from_millis(200), device.next())
            .await
            .is_err(),
        "a call the grant does not permit must never reach the device"
    );

    let lines = audit_lines(&fixture);
    let denied = lines.last().expect("the denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(403));
    assert_eq!(denied["device_id"], json!(device_id));
    assert_eq!(denied["tool"], json!("files.write"));
    assert!(
        !audit_text(&fixture).contains("denied-body-marker-3f1a"),
        "the audit records the tool, never its arguments"
    );
}

/// **A TOKEN THAT DID NOT CONSENT CANNOT ADD A FORWARD RULE, AND THE REFUSAL IS THE DEVICE'S.**
///
/// **THE CONSOLE DOES NOT REFUSE A DESTRUCTIVE CALL LOCALLY FOR A TOKEN.** `a_destructive_call_
/// without_token_consent_is_refused_immediately` shows the mechanism: the frame IS forwarded, the
/// DEVICE answers `-32002` from `authorize`, and the console rewrites the sentence so the operator
/// reads how to consent (`mint one with destructive consent`). A GRANT is refused before the frame
/// leaves; a token is not, because the token's consent travels with the call and the device is the
/// one that holds the flag.
///
/// So this asserts the shape `forward.add` actually has: the frame reaches the device, the device
/// refuses it by name, the operator gets the sentence, and `forward.list` — the same token, no
/// destructive flag — passes. The point is that `forward.add` is in the destructive set, which is a
/// row in the registry that can be forgotten; if it were absent, this test's device answer would be
/// never asked for and the call would succeed.
#[tokio::test]
async fn a_token_without_consent_cannot_add_a_forward_rule_but_can_list_them() {
    let fixture = Fixture::new("forward-destructive-consent");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xd4)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(
            &session,
            &device_id,
            "no-consent",
            &["forward.add", "forward.list"],
            false,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let plaintext = created["token"].as_str().expect("the token").to_owned();

    // 1. THE DESTRUCTIVE CALL REACHES THE DEVICE, WHICH REFUSES IT BY NAME.
    let call = json!({
        "jsonrpc": "2.0",
        "id": 71,
        "method": "tools/call",
        "params": {
            "name": "forward.add",
            "arguments": {
                "name": "denied",
                "listen": "127.0.0.1:18700",
                "target": "127.0.0.1:18701",
                "via": "u@127.0.0.1:22",
                "auth": { "kind": "password", "password": "never-recorded" }
            }
        },
    });
    let app = fixture.app();
    let request = post_token(&device_id, &plaintext, call.clone());
    let client = tokio::spawn(async move { send(app, request).await });

    let frame = next_json(&mut device).await;
    assert_eq!(
        frame["mcp"], call,
        "the frame is the one that was sent: {frame}"
    );
    answer_error(
        &mut device,
        &frame,
        json!({ "jsonrpc": "2.0", "id": 71, "error": { "code": -32002, "message": "'forward.add' is destructive and needs approval" } }),
    )
    .await;

    let (status, body) = client.await.expect("the client finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["error"]["code"], json!(-32002), "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("does not allow destructive calls")),
        "the operator reads how to consent: {body}"
    );
    // AND THE PASSWORD IS NOT IN THE RECORD, only the tool.
    assert!(
        !audit_text(&fixture).contains("never-recorded"),
        "the audit records the tool, never its arguments"
    );

    // 2. THE NON-DESTRUCTIVE CALL PASSES THE SAME TOKEN, so the refusal above is a consent check
    //    rather than a block on everything that names `forward`.
    let listing = json!({
        "jsonrpc": "2.0",
        "id": 72,
        "method": "tools/call",
        "params": { "name": "forward.list", "arguments": {} },
    });
    let app = fixture.app();
    let request = post_token(&device_id, &plaintext, listing.clone());
    let client = tokio::spawn(async move { send(app, request).await });
    let frame = next_json(&mut device).await;
    assert_eq!(frame["mcp"], listing, "{frame}");
    answer(
        &mut device,
        &frame,
        json!({ "content": [{ "type": "text", "text": "[]" }] }),
    )
    .await;
    let (status, body) = client.await.expect("the client finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["error"].is_null(), "the read is permitted: {body}");
}

#[tokio::test]
async fn the_forwarded_grant_reverifies_over_the_canonical_bytes() {
    let fixture = Fixture::new("mcp-forwarded-grant");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        pinned_device(&fixture, &server, &signing_key(0xc2)).await;
    let session = fixture.authenticate().await;
    let tools = vec!["files.read", "terminal.create"];
    let grant = fixture
        .create_grant_with_flag(&session, &device_id, &tools, 120, true)
        .await;
    let request = json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "tools/call",
        "params": { "name": "files.read", "arguments": {} },
    });

    let proxy = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({ "device_id": device_id, "grant": grant, "request": request }),
        ),
    );
    let device_side = async {
        // Advertising the pin lets the console push its owed epoch fact first; that control
        // frame is not the call this test is about.
        let frame = loop {
            let frame = next_json(&mut device).await;
            if frame.get("control").is_none() {
                break frame;
            }
        };
        assert_eq!(frame["mcp"], request);

        // The device receives the verified grant and can reconstruct the bytes with nothing but
        // this frame: the same field names, the same order and the same separators the console signs.
        let forwarded = &frame["grant"];
        let facts = forwarded["grant"]
            .as_object()
            .expect("the granted facts are an object");
        assert_eq!(
            facts.len(),
            6,
            "exactly the six canonical fields: {facts:?}"
        );
        let delivered_nonce = facts["nonce"]
            .as_str()
            .expect("a nonce in the forwarded grant")
            .to_owned();
        let delivered_device = facts["device_id"]
            .as_str()
            .expect("a device id in the forwarded grant");
        let delivered_tools: Vec<String> = facts["tools"]
            .as_array()
            .expect("tools in the forwarded grant")
            .iter()
            .map(|tool| tool.as_str().expect("a tool name").to_owned())
            .collect();
        let delivered_expiry = facts["expires_at_ms"]
            .as_u64()
            .expect("an expiry in the forwarded grant");
        let delivered_consent = facts["allow_destructive"]
            .as_bool()
            .expect("a destructive-consent flag in the forwarded grant");
        let delivered_epoch = facts["grant_epoch"]
            .as_u64()
            .expect("a grant epoch in the forwarded grant");
        assert_eq!(delivered_device, device_id);
        assert_eq!(delivered_tools, tools);
        assert_eq!(delivered_expiry, START_MS + 120_000);
        assert!(delivered_consent, "the operator's consent is forwarded");

        let canonical = format!(
            "grant\n{delivered_device}\n{}\n{delivered_expiry}\n{delivered_consent}\n{delivered_nonce}\n{delivered_epoch}",
            delivered_tools.join(","),
        );
        let signature = decode_signature(
            forwarded["signature"]
                .as_str()
                .expect("a signature in the forwarded grant"),
        );
        SigningKey::from_bytes(&GRANT_SEED)
            .verifying_key()
            .verify_strict(canonical.as_bytes(), &signature)
            .expect("the forwarded grant re-verifies over exactly the canonical bytes");

        answer(
            &mut device,
            &frame,
            json!({ "jsonrpc": "2.0", "id": 11, "result": { "ok": true } }),
        )
        .await;
    };

    let ((status, body), ()) = tokio::join!(proxy, device_side);
    assert_eq!(status, StatusCode::OK, "mcp: {body}");
    assert_eq!(body["result"], json!({ "ok": true }));
}

#[tokio::test]
async fn a_tool_call_without_a_tool_name_is_a_json_rpc_error() {
    let fixture = Fixture::new("mcp-tool-missing");
    let (device_id, _token) = fixture.register(&signing_key(0xc3)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;
    let request = json!({
        "jsonrpc": "2.0",
        "id": 12,
        "method": "tools/call",
        "params": { "arguments": {} },
    });

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({ "device_id": device_id, "grant": grant, "request": request }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "refusal: {body}");
    assert_eq!(body["id"], json!(12));
    assert_eq!(body["error"]["code"], json!(-32602));

    let lines = audit_lines(&fixture);
    let denied = lines.last().expect("the denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(400));
    assert_eq!(denied["detail"], json!("invalid_tool_call"));
}

#[tokio::test]
async fn a_device_json_rpc_error_is_forwarded_as_200_unchanged() {
    let fixture = Fixture::new("mcp-error");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token) = fixture.register(&signing_key(0x9a)).await;
    let mut device = open_channel(&server, &device_id, &token)
        .await
        .expect("the device channel");
    tokio::task::yield_now().await;

    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;
    let request = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "files.read",
        "params": { "path": "nope" },
    });
    let error = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "error": {
            "code": -32601,
            "message": "no such tool",
            "data": { "tool": "files.nope" },
        },
    });

    let proxy = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({ "device_id": device_id, "grant": grant, "request": request }),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], request);
        let reply = json!({ "id": frame["id"].clone(), "error": error.clone() });
        device
            .send(WsMessage::Text(reply.to_string()))
            .await
            .expect("the device answers with an error envelope");
    };

    let ((status, body), ()) = tokio::join!(proxy, device_side);

    assert_eq!(
        status,
        StatusCode::OK,
        "a JSON-RPC error is an answer, not a gateway failure"
    );
    assert_eq!(
        body, error,
        "the JSON-RPC error body is forwarded unchanged"
    );
}

#[tokio::test]
async fn an_mcp_call_requires_an_operator_session() {
    let fixture = Fixture::new("mcp-no-session");

    let (status, body) = send(
        fixture.app(),
        post_json(
            "/mcp",
            json!({
                "device_id": "ab".repeat(32),
                "grant": {
                    "grant": {
                        "device_id": "ab".repeat(32),
                        "tools": ["files.read"],
                        "expires_at_ms": START_MS + 60_000,
                        "allow_destructive": false,
                    },
                    "signature": "00".repeat(64),
                },
                "request": { "jsonrpc": "2.0", "id": 1, "method": "tools/list" },
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({ "error": "unauthorized" }));
}

#[tokio::test]
async fn an_mcp_call_to_an_unregistered_device_is_404() {
    let fixture = Fixture::new("mcp-unknown-device");
    let session = fixture.authenticate().await;
    let device_id = "ab".repeat(32);

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": device_id,
                "grant": {
                    "grant": {
                        "device_id": device_id,
                        "tools": ["files.read"],
                        "expires_at_ms": START_MS + 60_000,
                        "allow_destructive": false,
                    },
                    "signature": "00".repeat(64),
                },
                "request": { "jsonrpc": "2.0", "id": 1, "method": "tools/list" },
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"], json!("unknown_device"));
    let message = body["message"]
        .as_str()
        .expect("a missing machine says to check the id");
    assert!(message.contains("no machine"), "{message}");
    assert!(message.contains("Machines page"), "{message}");
}

#[tokio::test]
async fn a_request_with_no_channel_waits_then_is_503_device_reconnecting() {
    let fixture = Fixture::new("mcp-reconnecting");
    let (device_id, _token) = fixture.register(&signing_key(0x93)).await;
    let session = fixture.authenticate().await;

    let started = std::time::Instant::now();
    let (status, headers, body) = send_with_headers(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": device_id,
                "request": { "jsonrpc": "2.0", "id": 1, "method": "tools/list" },
            }),
        ),
    )
    .await;
    let elapsed = started.elapsed();

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        headers
            .get(header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok()),
        Some("1"),
        "a missing channel is safe to retry, and the header says so"
    );
    assert_eq!(
        body,
        json!({
            "error": "device reconnecting",
            "message": "this machine is reconnecting; try again in a moment",
            "retry_after_ms": 1000,
            "delivery": "not_sent",
        }),
        "a missing channel is retryable, never a silent drop"
    );
    assert!(
        elapsed >= Duration::from_millis(1900),
        "the request waits for a replacement channel before giving up: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "the wait is bounded at two seconds: {elapsed:?}"
    );

    let lines = audit_lines(&fixture);
    let denied = lines.last().expect("the denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(503));
    assert_eq!(denied["detail"], json!("device reconnecting"));
}

#[tokio::test]
async fn an_expired_grant_is_refused() {
    let fixture = Fixture::new("mcp-expired-grant");
    let (device_id, _token) = fixture.register(&signing_key(0x94)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;

    fixture.advance_ms(60_000);
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": device_id,
            "grant": grant,
                "request": { "jsonrpc": "2.0", "id": 1, "method": "tools/list" },
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body, json!({ "error": "grant_expired" }));
}

#[tokio::test]
async fn a_grant_that_names_another_device_is_refused() {
    let fixture = Fixture::new("mcp-foreign-grant");
    let (device_id, _token) = fixture.register(&signing_key(0x95)).await;
    let (other_id, _) = fixture.register(&signing_key(0x96)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &other_id, 60).await;

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": device_id,
            "grant": grant,
                "request": { "jsonrpc": "2.0", "id": 1, "method": "tools/list" },
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body, json!({ "error": "grant_device_mismatch" }));
}

#[tokio::test]
async fn a_tampered_grant_is_refused() {
    let fixture = Fixture::new("mcp-tampered-grant");
    let (device_id, _token) = fixture.register(&signing_key(0x97)).await;
    let session = fixture.authenticate().await;
    let mut grant = fixture.create_grant(&session, &device_id, 60).await;
    grant["grant"]["tools"] = json!(["files.write"]);

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": device_id,
            "grant": grant,
                "request": { "jsonrpc": "2.0", "id": 1, "method": "tools/list" },
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body, json!({ "error": "invalid_grant_signature" }));
}

#[tokio::test]
async fn two_hundred_requests_against_a_wedged_device_stay_bounded_and_busy() {
    // The bounds the proxy promises: 64 frames may be queued for one socket, and no more than 32
    // requests may be in flight for one device. A wedged device cannot turn either into memory the
    // console holds without limit.
    const CHANNEL_CAP: u64 = 64;
    const IN_FLIGHT_CAP: usize = 32;

    let fixture = Fixture::with_timeout("mcp-bounded", Duration::from_millis(500));
    let server = TestServer::start(&fixture.console).await;
    // The device opens its channel and then never reads: the socket is wedged.
    let (device_id, _token, _device) =
        connected_device(&fixture, &server, &signing_key(0xc4)).await;
    let session = fixture.authenticate().await;

    let mut calls = Vec::new();
    for _ in 0..200 {
        let app = fixture.app();
        let request = post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": device_id,
                "request": { "jsonrpc": "2.0", "id": 1, "method": "tools/list" },
            }),
        );
        calls.push(tokio::spawn(async move {
            send_with_headers(app, request).await
        }));
    }

    let mut busy = 0;
    let mut timed_out = 0;
    for call in calls {
        let (status, headers, body) = call.await.expect("the proxy task finishes");
        match status {
            StatusCode::SERVICE_UNAVAILABLE => {
                assert_eq!(
                    body,
                    json!({ "error": "device busy", "retry_after_ms": 250, "delivery": "not_sent" }),
                    "an over-cap request is refused, not queued"
                );
                assert_eq!(
                    headers
                        .get(header::RETRY_AFTER)
                        .and_then(|value| value.to_str().ok()),
                    Some("1"),
                    "the busy refusal is retryable and says so in the header too"
                );
                busy += 1;
            }
            StatusCode::GATEWAY_TIMEOUT => {
                assert_eq!(body, json!({ "error": "device timeout" }));
                timed_out += 1;
            }
            other => panic!("unexpected status {other}: {body}"),
        }
    }
    assert_eq!(
        busy,
        200 - IN_FLIGHT_CAP,
        "the excess is refused rather than retained"
    );
    assert_eq!(
        timed_out, IN_FLIGHT_CAP,
        "only the capped in-flight requests wait for an answer"
    );

    let (status, health) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    let peak = health["max_queued_frames"]
        .as_u64()
        .expect("health reports the queue high-water mark");
    assert!(
        peak <= CHANNEL_CAP,
        "the channel depth never exceeds its cap: {peak} > {CHANNEL_CAP}"
    );
    assert!(
        peak <= IN_FLIGHT_CAP as u64,
        "the in-flight cap keeps the queue below the channel cap: {peak}"
    );
}

#[tokio::test]
async fn a_device_that_never_answers_is_a_504() {
    let fixture = Fixture::with_timeout("mcp-timeout", Duration::from_millis(100));
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token) = fixture.register(&signing_key(0x98)).await;
    let _device = open_channel(&server, &device_id, &token)
        .await
        .expect("the device channel");
    let session = fixture.authenticate().await;

    let mut outcome = None;
    for _ in 0..40 {
        let (status, body) = send(
            fixture.app(),
            post_json_bearer(
                "/mcp",
                &session,
                json!({
                    "device_id": device_id,
                        "request": { "jsonrpc": "2.0", "id": 1, "method": "tools/list" },
                }),
            ),
        )
        .await;
        if status != StatusCode::SERVICE_UNAVAILABLE {
            outcome = Some((status, body));
            break;
        }
        // The upgrade callback may not have registered the channel yet; retry the cheap way.
        tokio::task::yield_now().await;
    }

    let (status, body) = outcome.expect("the channel registers and then times out");
    assert_eq!(status, StatusCode::GATEWAY_TIMEOUT);
    assert_eq!(body, json!({ "error": "device timeout" }));

    let lines = audit_lines(&fixture);
    let denied = lines.last().expect("the denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(504));
    assert_eq!(denied["detail"], json!("device timeout"));
}

#[tokio::test]
async fn a_request_that_arrives_between_channels_waits_for_the_next_one() {
    let fixture = Fixture::new("channel-reconnect-wait");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token) = fixture.register(&signing_key(0xb1)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let request = post_json_bearer(
        "/mcp",
        &session,
        json!({
            "device_id": device_id.clone(),
            "request": { "jsonrpc": "2.0", "id": 7, "method": "tools/list" },
        }),
    );
    let started = std::time::Instant::now();
    let proxy = tokio::spawn(async move { send(app, request).await });

    // No channel is live when the request arrives. The device dials back in well inside the
    // two-second bound, and the queued exchange runs on the channel that replaces it.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut device = open_channel(&server, &device_id, &token)
        .await
        .expect("the replacement channel");
    let frame = next_json(&mut device).await;
    answer(
        &mut device,
        &frame,
        json!({ "jsonrpc": "2.0", "id": 7, "result": { "ok": true } }),
    )
    .await;

    let (status, body) = proxy.await.expect("the proxy task finishes");
    assert_eq!(status, StatusCode::OK, "mcp: {body}");
    assert_eq!(body["result"], json!({ "ok": true }));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the new channel was found inside the bound: {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn a_replaced_channel_fails_an_in_flight_request_as_502_without_retry_after() {
    let fixture = Fixture::new("channel-replaced-in-flight");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb2)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let request = post_json_bearer(
        "/mcp",
        &session,
        json!({
            "device_id": device_id.clone(),
            "request": { "jsonrpc": "2.0", "id": 7, "method": "tools/list" },
        }),
    );
    let started = std::time::Instant::now();
    let proxy = tokio::spawn(async move { send_with_headers(app, request).await });

    let frame = next_json(&mut device).await;
    assert_eq!(
        frame["mcp"]["method"],
        json!("tools/list"),
        "the request really was written to the old channel"
    );

    let _replacement = open_channel(&server, &device_id, &token)
        .await
        .expect("the replacement channel");

    let (status, headers, body) = proxy.await.expect("the proxy task finishes");
    assert_eq!(
        status,
        StatusCode::BAD_GATEWAY,
        "a frame that was written and never answered is a gateway fault"
    );
    assert!(
        headers.get(header::RETRY_AFTER).is_none(),
        "the device may have executed it: the answer must not tell the client to retry"
    );
    assert_eq!(
        body,
        json!({ "error": "device disconnected" }),
        "an unanswered frame is not falsely retryable"
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the in-flight request failed inside the bound: {:?}",
        started.elapsed()
    );

    let lines = audit_lines(&fixture);
    let denied = lines.last().expect("the denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(502));
    assert_eq!(denied["detail"], json!("device disconnected"));
}

#[tokio::test]
async fn a_channel_that_dies_mid_request_is_502() {
    let fixture = Fixture::new("channel-dies-in-flight");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb3)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let request = post_json_bearer(
        "/mcp",
        &session,
        json!({
            "device_id": device_id,
            "request": { "jsonrpc": "2.0", "id": 7, "method": "tools/list" },
        }),
    );
    let proxy = tokio::spawn(async move { send_with_headers(app, request).await });

    let _frame = next_json(&mut device).await;
    drop(device);

    let (status, headers, body) = tokio::time::timeout(Duration::from_secs(5), proxy)
        .await
        .expect("the proxy returns when its channel dies")
        .expect("the proxy task finishes");
    assert_eq!(
        status,
        StatusCode::BAD_GATEWAY,
        "a channel that closed is an unknown outcome, not a retryable outage"
    );
    assert!(
        headers.get(header::RETRY_AFTER).is_none(),
        "the outcome is unknown; no retry hint"
    );
    assert_eq!(body, json!({ "error": "device disconnected" }));
}

#[tokio::test]
async fn unauthenticated_denials_are_rated_and_cannot_rotate_the_audit() {
    const CAP: u64 = 200;
    let fixture = Fixture::with_audit_cap("denial-rate-limit", CAP);
    let session = fixture.authenticate().await;
    fixture.enroll(&session).await;

    for _ in 0..200 {
        let (status, _) = send(fixture.app(), get("/fleet", None)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    // The authenticated index is untouched: one enroll line, no rotation, no denial text.
    let audit = audit_lines(&fixture);
    assert_eq!(
        audit.len(),
        2,
        "the sign-in and the enroll: authenticated actions, no denial"
    );
    assert_eq!(audit[0]["kind"], json!("auth"));
    assert_eq!(audit[1]["kind"], json!("enroll"));
    assert!(
        !fixture.config.data.join("audit.1.jsonl").exists(),
        "unauthenticated traffic must not rotate the audit"
    );
    assert!(!audit_text(&fixture).contains("unauthorized"));

    // The denial log holds the first window and suppresses the rest.
    let denials = denial_lines(&fixture);
    assert_eq!(
        denials.len(),
        100,
        "one window holds at most 100 lines; the summary arrives with the next window"
    );
    for line in &denials {
        assert_eq!(line["kind"], json!("denied"));
        assert_eq!(line["status"], json!(401));
        assert_eq!(line["detail"], json!("unauthorized"));
    }

    // The window rolls on the injected clock: one summary accounts for the 100 suppressed, then the
    // new window's first line is written.
    fixture.advance_ms(60_000);
    let (status, _) = send(fixture.app(), get("/fleet", None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let denials = denial_lines(&fixture);
    assert_eq!(denials.len(), 102);
    let summary = &denials[100];
    assert_eq!(summary["kind"], json!("denied"));
    assert_eq!(summary["status"], json!(429));
    assert_eq!(summary["detail"], json!("suppressed 100"));
    assert_eq!(summary["ts_ms"], json!(START_MS + 60_000));
    assert_eq!(denials[101]["status"], json!(401));
}

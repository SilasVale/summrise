//! the live tool catalogue and plugin tools.

use crate::common::{
    aggregate_request, aggregate_token_for, answer, get, next_json, post_standard, present_device,
    send, send_with_headers, signing_key, wait_until_offline, Fixture, TestServer,
};
use axum::http::header;
use axum::http::StatusCode;
use serde_json::json;
use serde_json::Value;
use std::time::Duration;

// ---- the live catalogue and plugin-tool token scopes (capability hub B1/B2) --------------------

/// `GET /fleet/:id/tools` is a real `tools/list` over the device channel, under the operator's own
/// scope. The console adds only the source/capability classification; the device's list is the
/// list.
#[tokio::test]
async fn the_live_catalogue_reads_the_devices_own_tools_list() {
    let fixture = Fixture::new("live-catalogue");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xb6)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let uri = format!("/fleet/{device_id}/tools");
    let session_for_read = session.clone();
    let read = tokio::spawn(async move { send(app, get(&uri, Some(&session_for_read))).await });

    let frame = next_json(&mut device).await;
    assert_eq!(frame["mcp"]["method"], json!("tools/list"), "{frame}");
    assert_eq!(
        frame["token"]["token_id"],
        json!("operator"),
        "the live read uses the operator's existing scope, not a second credential"
    );
    assert_eq!(frame["token"]["device_id"], json!(device_id));
    assert_eq!(frame["token"]["scopes"], json!(["*"]));
    answer(
        &mut device,
        &frame,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": { "tools": [
                {
                    "name": "terminal.create",
                    "description": "Start a session.",
                    "inputSchema": { "type": "object", "properties": {} },
                },
                {
                    "name": "hello.greet",
                    "description": "Greet someone.",
                    "inputSchema": {
                        "type": "object",
                        "properties": { "who": { "type": "string" } },
                        "required": ["who"],
                    },
                    "annotations": { "destructiveHint": false },
                },
            ]},
        }),
    )
    .await;

    let (status, body) = read.await.expect("the read finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({ "tools": [
            {
                "name": "terminal.create",
                "description": "Start a session.",
                "inputSchema": { "type": "object", "properties": {} },
                "source": "builtin",
                "capability": "terminal",
                "destructive": true,
            },
            {
                "name": "hello.greet",
                "description": "Greet someone.",
                "inputSchema": {
                    "type": "object",
                    "properties": { "who": { "type": "string" } },
                    "required": ["who"],
                },
                "source": "plugin:hello",
                "capability": "hello",
                "destructive": false,
            },
        ]}),
        "the page's contract is name/description/inputSchema/source/capability/destructive"
    );
}

/// An empty advertisement is a 200 with `[]`: the page uses the empty list to detect an older
/// build, so it must not be an error.
#[tokio::test]
async fn the_live_catalogue_serves_an_empty_device_list_as_200() {
    let fixture = Fixture::new("live-catalogue-empty");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xb7)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let uri = format!("/fleet/{device_id}/tools");
    let session_for_read = session.clone();
    let read = tokio::spawn(async move { send(app, get(&uri, Some(&session_for_read))).await });
    let frame = next_json(&mut device).await;
    answer(
        &mut device,
        &frame,
        json!({ "jsonrpc": "2.0", "id": 1, "result": { "tools": [] } }),
    )
    .await;

    let (status, body) = read.await.expect("the read finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "tools": [] }));
}

/// A device with no channel is 503 with a sentence, never a cached or static list.
#[tokio::test]
async fn the_live_catalogue_is_503_when_the_device_is_offline() {
    let fixture = Fixture::new("live-catalogue-offline");
    let (device_id, _token) = fixture.register(&signing_key(0xb8)).await;
    let session = fixture.authenticate().await;
    // The device was registered 5 h 21 m ago and never opened a channel: the age is the silence
    // since the console's last evidence, not a reconnect it cannot observe.
    fixture.advance_ms((5 * 60 + 21) * 60_000);

    let (status, body) = send(
        fixture.app(),
        get(&format!("/fleet/{device_id}/tools"), Some(&session)),
    )
    .await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["error"], json!("device not connected"));
    assert_eq!(
        body["message"],
        json!("this machine is not connected since 5h 21m ago; connect it, then try again")
    );
    assert!(
        body.get("retry_after_ms").is_none(),
        "a five-hour silence is not a retry-in-a-second: {body}"
    );
    assert!(
        body["message"]
            .as_str()
            .expect("a sentence")
            .contains("connect"),
        "the sentence names the action"
    );
}

/// **ONE SILENCE, ONE SENTENCE.** The tool read and both MCP doors derive the same state from the
/// same last frame: five hours after the machine was heard, none of them promises a reconnect.
#[tokio::test]
async fn the_mcp_door_and_the_tool_read_state_the_same_silence() {
    let fixture = Fixture::new("silence-one-sentence");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, device) = present_device(&fixture, &server, &signing_key(0xbf)).await;
    let session = fixture.authenticate().await;
    drop(device);
    wait_until_offline(fixture.app(), &session, &device_id).await;
    fixture.advance_ms((5 * 60 + 21) * 60_000);

    let grant = fixture.create_grant(&session, &device_id, 600).await;
    let (status, headers, body) = send_with_headers(
        fixture.app(),
        post_standard(
            &device_id,
            &grant,
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["error"], json!("device not connected"));
    assert_eq!(
        body["message"],
        json!("this machine is not connected since 5h 21m ago; connect it, then try again")
    );
    assert!(
        body.get("retry_after_ms").is_none(),
        "a five-hour silence is not a retry-in-a-second: {body}"
    );
    assert!(
        !headers.contains_key(header::RETRY_AFTER),
        "the HTTP half must not promise a retry either"
    );

    let (read_status, read_body) = send(
        fixture.app(),
        get(&format!("/fleet/{device_id}/tools"), Some(&session)),
    )
    .await;
    assert_eq!(read_status, status);
    let mut expected_read_body = body.clone();
    assert_eq!(
        expected_read_body
            .as_object_mut()
            .expect("the MCP transport error is an object")
            .remove("delivery"),
        Some(json!("not_sent")),
        "the MCP request separately proves it was not sent"
    );
    assert_eq!(
        read_body, expected_read_body,
        "the operator's read and the MCP door say the same thing about the same silence"
    );

    let (_token_id, fleet) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&device_id),
        &["state.get"],
    )
    .await;
    let (status, headers, aggregate_body) = send_with_headers(
        fixture.app(),
        aggregate_request(
            &fleet,
            json!({
                "jsonrpc": "2.0", "id": 7, "method": "tools/call",
                "params": {"name": "state.get", "arguments": {"device": device_id}}
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{aggregate_body}");
    assert_eq!(
        aggregate_body, body,
        "/mcp/all's state.get repeats the tool read's sentence for the same machine"
    );
    assert!(!headers.contains_key(header::RETRY_AFTER));
}

/// **"RECONNECTING" IS ONLY FOR A RECENT ATTEMPT.** A channel that closed a moment ago is between
/// connections; the same facts, read by both doors, still say reconnecting and still invite a retry.
#[tokio::test]
async fn a_device_heard_moments_ago_is_reconnecting_on_both_doors() {
    let fixture = Fixture::new("reconnect-recent");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, device) = present_device(&fixture, &server, &signing_key(0xc0)).await;
    let session = fixture.authenticate().await;
    drop(device);
    wait_until_offline(fixture.app(), &session, &device_id).await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;

    let (status, headers, body) = send_with_headers(
        fixture.app(),
        post_standard(
            &device_id,
            &grant,
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["error"], json!("device reconnecting"));
    assert_eq!(
        body["message"],
        json!("this machine is reconnecting; try again in a moment")
    );
    assert_eq!(body["retry_after_ms"], json!(1_000));
    assert_eq!(
        headers
            .get(header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok()),
        Some("1")
    );

    let (read_status, read_body) = send(
        fixture.app(),
        get(&format!("/fleet/{device_id}/tools"), Some(&session)),
    )
    .await;
    assert_eq!(read_status, status);
    let mut expected_read_body = body.clone();
    assert_eq!(
        expected_read_body
            .as_object_mut()
            .expect("the MCP transport error is an object")
            .remove("delivery"),
        Some(json!("not_sent")),
        "the MCP request separately proves it was not sent"
    );
    assert_eq!(read_body, expected_read_body);
}

/// A device that takes the frame and does not answer inside the console's bound is 504.
#[tokio::test]
async fn the_live_catalogue_is_504_when_the_device_does_not_answer() {
    let fixture = Fixture::with_timeout("live-catalogue-timeout", Duration::from_millis(50));
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, _device) = present_device(&fixture, &server, &signing_key(0xb9)).await;
    let session = fixture.authenticate().await;

    let (status, body) = send(
        fixture.app(),
        get(&format!("/fleet/{device_id}/tools"), Some(&session)),
    )
    .await;

    assert_eq!(status, StatusCode::GATEWAY_TIMEOUT, "{body}");
    assert_eq!(body["error"], json!("device timeout"));
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|message| message.contains("did not answer")),
        "the refusal says what happened: {body}"
    );
}

/// An answer that is not a tool list is a 500 upstream fault, not an empty catalogue.
#[tokio::test]
async fn the_live_catalogue_is_500_when_the_device_answers_malformed() {
    let fixture = Fixture::new("live-catalogue-malformed");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xba)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let uri = format!("/fleet/{device_id}/tools");
    let session_for_read = session.clone();
    let read = tokio::spawn(async move { send(app, get(&uri, Some(&session_for_read))).await });
    let frame = next_json(&mut device).await;
    answer(
        &mut device,
        &frame,
        json!({ "jsonrpc": "2.0", "id": 1, "result": { "tools": "not a list" } }),
    )
    .await;

    let (status, body) = read.await.expect("the read finishes");
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(body["error"], json!("malformed_tools"));
}


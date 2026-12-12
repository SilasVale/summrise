//! the live tool catalogue and plugin tools.

use crate::common::{
    aggregate_request, aggregate_token_for, answer, get, next_json, post_json_bearer,
    post_standard, present_device, send, send_with_headers, signing_key, wait_until_offline,
    Fixture, TestServer,
};
use axum::http::header;
use axum::http::StatusCode;
use serde_json::json;
use serde_json::Value;
use std::fs;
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

/// A token may name a plugin tool only when the target device's live `tools/list` advertises it.
/// The stored record is the existing shape; the plugin name is just another tool string.
#[tokio::test]
async fn a_token_can_scope_a_plugin_tool_the_device_advertises() {
    let fixture = Fixture::new("plugin-token-online");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _device_token, mut device) =
        present_device(&fixture, &server, &signing_key(0xd0)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let session_for_create = session.clone();
    let device_for_create = device_id.clone();
    let create = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/tokens",
                &session_for_create,
                json!({
                    "name": "hello",
                    "device_id": device_for_create,
                    "tools": ["files.read", "hello.greet"],
                    "allow_destructive": false,
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    assert_eq!(frame["mcp"]["method"], json!("tools/list"), "{frame}");
    assert_eq!(frame["token"]["token_id"], json!("operator"));
    answer(
        &mut device,
        &frame,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": { "tools": [{
                "name": "hello.greet",
                "description": "Greet someone.",
                "inputSchema": { "type": "object", "properties": {} },
            }]},
        }),
    )
    .await;

    let (status, created) = create.await.expect("the create finishes");
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["tools"], json!(["files.read", "hello.greet"]));
    assert!(created["token"]
        .as_str()
        .expect("the plaintext is returned once")
        .starts_with("srm_"));

    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(list[0]["tools"], json!(["files.read", "hello.greet"]));

    // The plugin name is a string in the existing `tools` list; the fields a plugin token adds are
    // the door every token now carries and the owner every token is bound to.
    let text = fs::read_to_string(fixture.config.data.join("tokens.json"))
        .expect("the token file is written");
    let stored: Value = serde_json::from_str(&text).expect("the token file is JSON");
    let mut keys: Vec<&str> = stored[0]
        .as_object()
        .expect("a stored record")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "allow_destructive",
            "created_at_ms",
            "device_id",
            "grant_epoch",
            "hash",
            "id",
            "kind",
            "name",
            "owner_hex",
            "role",
            "tools"
        ],
        "a plugin tool adds no field to the record (the epoch and the role are credential claims): \
         {stored}"
    );
}

/// Offline with a plugin tool is a 400 that names the action, not a token minted against a list
/// the console never read.
#[tokio::test]
async fn a_plugin_tool_is_refused_while_the_device_is_offline() {
    let fixture = Fixture::new("plugin-token-offline");
    let (device_id, _token) = fixture.register(&signing_key(0xd1)).await;
    let session = fixture.authenticate().await;

    let (status, body) = fixture
        .create_token(&session, &device_id, "hello", &["hello.greet"], false)
        .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], json!("unknown_tool"));
    let message = body["message"]
        .as_str()
        .expect("the refusal has a sentence");
    assert!(message.contains("hello.greet"), "{message}");
    assert!(
        message.contains("connect the machine, then mint the token"),
        "the sentence names the action: {message}"
    );

    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(list, json!([]), "a refused mint writes nothing: {list}");
}

/// Online but not advertising the name is still a 400: the live list is the authority, so a typo
/// cannot become a token scope.
#[tokio::test]
async fn a_plugin_tool_the_device_does_not_advertise_is_refused() {
    let fixture = Fixture::new("plugin-token-unknown");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xd2)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let session_for_create = session.clone();
    let device_for_create = device_id.clone();
    let create = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/tokens",
                &session_for_create,
                json!({
                    "name": "typo",
                    "device_id": device_for_create,
                    "tools": ["hello.nope"],
                    "allow_destructive": false,
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    assert_eq!(frame["mcp"]["method"], json!("tools/list"), "{frame}");
    answer(
        &mut device,
        &frame,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": { "tools": [{
                "name": "hello.greet",
                "inputSchema": { "type": "object", "properties": {} },
            }]},
        }),
    )
    .await;

    let (status, body) = create.await.expect("the create finishes");
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], json!("unknown_tool"));
    assert_eq!(
        body["message"],
        json!("the device does not advertise hello.nope; connect it and try again")
    );

    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(list, json!([]), "a refused mint writes nothing: {list}");
}

/// An aggregate token's scope is one list for every device, so v1 keeps it registry-only and says
/// plugin tools are per-device rather than minting a scope most of the fleet cannot honour.
#[tokio::test]
async fn an_aggregate_token_cannot_scope_a_plugin_tool() {
    let fixture = Fixture::new("plugin-token-aggregate");
    let (device_id, _token) = fixture.register(&signing_key(0xd3)).await;
    let session = fixture.authenticate().await;

    let (status, body) = fixture
        .create_aggregate_token(&session, "all", &[device_id], &["hello.greet"])
        .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], json!("unknown_tool"));
    let message = body["message"]
        .as_str()
        .expect("the refusal has a sentence");
    assert!(
        message.contains("per-device"),
        "the sentence names the v1 rule: {message}"
    );
}

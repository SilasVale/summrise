//! aggregate tokens and the aggregate MCP door.

use crate::common::{
    aggregate_request, aggregate_token_for, answer, audit_lines, audit_text, authenticate_on,
    connected_device, get, hex_encode, next_json, open_channel, ping_request, post_json_bearer,
    post_token, present_device, send, send_with_headers, signing_key, tool_result, Fixture,
    TestServer,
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
async fn an_aggregate_token_is_created_and_listed_without_a_secret() {
    let fixture = Fixture::new("aggregate-token-create");
    let session = fixture.authenticate().await;
    let (a, _) = fixture.register(&signing_key(0x70)).await;
    let (b, _) = fixture.register(&signing_key(0x71)).await;
    let (status, created) = fixture
        .create_aggregate_token(&session, "all", &[a.clone(), b.clone()], &["files.read"])
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(
        created["kind"],
        json!("fleet"),
        "the metadata names the fleet door"
    );
    assert_eq!(created["device_ids"], json!([a.clone(), b.clone()]));
    assert_eq!(created["device_id"], json!(""));
    assert!(created["token"].as_str().unwrap().starts_with("srm_"));

    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(list[0]["kind"], json!("fleet"));
    assert_eq!(list[0]["device_ids"], json!([a, b]));
    assert!(list[0].get("token").is_none());
}

/// Removing a device takes the tokens that could reach it — including an aggregate token that
/// merely LISTS it, which its per-device page never shows, so nobody could revoke it by hand.
#[tokio::test]
async fn removing_a_device_revokes_the_aggregate_tokens_that_list_it() {
    let fixture = Fixture::new("aggregate-token-device-removal");
    let session = fixture.authenticate().await;
    let (a, _) = fixture.register(&signing_key(0x73)).await;
    let (b, _) = fixture.register(&signing_key(0x74)).await;
    let (status, created) = fixture
        .create_aggregate_token(&session, "all", &[a.clone(), b.clone()], &["files.read"])
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");

    let request = Request::builder()
        .method("DELETE")
        .uri(format!("/fleet/{a}"))
        .header(header::AUTHORIZATION, format!("Bearer {session}"))
        .body(Body::empty())
        .expect("the request builds");
    let (status, _) = send(fixture.app(), request).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert!(
        list.as_array().expect("a list").is_empty(),
        "the aggregate token went with the device it could reach: {list}"
    );
}

#[tokio::test]
async fn a_token_create_requires_exactly_one_scope() {
    let fixture = Fixture::new("aggregate-token-scope");
    let session = fixture.authenticate().await;
    let (device, _) = fixture.register(&signing_key(0x72)).await;
    let body = json!({ "name": "x", "tools": ["files.read"] });
    let (status, _) = send(fixture.app(), post_json_bearer("/tokens", &session, body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let body = json!({
        "name": "x", "device_id": device, "device_ids": [device], "tools": ["files.read"]
    });
    let (status, _) = send(fixture.app(), post_json_bearer("/tokens", &session, body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn an_aggregate_token_validates_every_device_in_its_scope() {
    let fixture = Fixture::new("aggregate-token-validate");
    let session = fixture.authenticate().await;
    let (device, _) = fixture.register(&signing_key(0x73)).await;
    let (status, _) = send(
        fixture.app(),
        post_json_bearer(
            "/tokens",
            &session,
            json!({ "name": "x", "device_ids": [], "tools": ["files.read"] }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "an empty scope is refused");

    let (status, _) = send(
        fixture.app(),
        post_json_bearer(
            "/tokens",
            &session,
            json!({ "name": "x", "device_ids": [device.clone(), device], "tools": ["files.read"] }),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a duplicate device is refused"
    );

    let (status, _) = send(
        fixture.app(),
        post_json_bearer(
            "/tokens",
            &session,
            json!({ "name": "x", "device_ids": ["ff".repeat(32)], "tools": ["files.read"] }),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "an unknown device is refused"
    );
}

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
    let (b, _tb, mut db) = connected_device(&fixture, &server, &signing_key(0xaf)).await;
    let session = fixture.authenticate().await;
    let (status, renamed) = send(
        fixture.app(),
        post_json_bearer(
            &format!("/fleet/{b}/name"),
            &session,
            json!({ "name": "bench" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "rename: {renamed}");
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
    let (c, _tc, _dc) = connected_device(&fixture, &server, &signing_key(0xb1)).await;
    let session = fixture.authenticate().await;
    let (status, renamed) = send(
        fixture.app(),
        post_json_bearer(
            &format!("/fleet/{c}/name"),
            &session,
            json!({ "name": "attic" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "rename: {renamed}");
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
    let (a, _ta, _da) = connected_device(&fixture, &server, &signing_key(0xb2)).await;
    let (b, _tb, _db) = connected_device(&fixture, &server, &signing_key(0xb3)).await;
    let session = fixture.authenticate().await;
    for id in [&a, &b] {
        let (status, renamed) = send(
            fixture.app(),
            post_json_bearer(
                &format!("/fleet/{id}/name"),
                &session,
                json!({ "name": "bench" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "rename: {renamed}");
    }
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

#[tokio::test]
async fn a_created_token_is_shown_once_and_only_its_hash_is_stored() {
    let fixture = Fixture::new("token-create");
    let (device_id, _token) = fixture.register(&signing_key(0xb0)).await;
    let session = fixture.authenticate().await;
    let now = fixture.now_ms();

    let (status, created) = fixture
        .create_token(
            &session,
            &device_id,
            "  laptop-dsh  ",
            &["files.read", "memory.search"],
            false,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let plaintext = created["token"]
        .as_str()
        .expect("the create response carries the token")
        .to_owned();
    assert!(plaintext.starts_with("srm_"), "{plaintext}");
    assert_eq!(plaintext.len(), 68, "srm_ plus 64 hex: {plaintext}");
    assert!(
        plaintext[4..]
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
        "the body is 64 lowercase hex: {plaintext}"
    );
    assert_eq!(created["name"], json!("laptop-dsh"), "the name is trimmed");
    assert_eq!(
        created["kind"],
        json!("device"),
        "the metadata names the door the token opens"
    );
    assert_eq!(created["device_id"], json!(device_id));
    assert_eq!(created["tools"], json!(["files.read", "memory.search"]));
    assert_eq!(created["allow_destructive"], json!(false));
    assert_eq!(created["created_at_ms"], json!(now));
    let id = created["id"].as_str().expect("an id").to_owned();

    let (status, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let list = list.as_array().expect("a list");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["id"], json!(id));
    assert_eq!(list[0]["name"], json!("laptop-dsh"));
    assert_eq!(list[0]["kind"], json!("device"));
    assert_eq!(list[0]["device_id"], json!(device_id));
    assert_eq!(list[0]["tools"], json!(["files.read", "memory.search"]));
    assert!(
        list[0].get("token").is_none(),
        "the list never repeats the secret: {}",
        list[0]
    );
    assert!(
        list[0].get("hash").is_none(),
        "the list carries no hash: {}",
        list[0]
    );

    let on_disk = fs::read_to_string(fixture.config.data.join("tokens.json"))
        .expect("the tokens file is readable");
    let hash = hex_encode(&Sha256::digest(plaintext.as_bytes()));
    assert!(
        on_disk.contains(&hash),
        "the file keeps the hash: {on_disk}"
    );
    assert!(
        on_disk.contains("\"kind\":\"device\""),
        "the file writes the door it opens: {on_disk}"
    );
    assert!(
        !on_disk.contains(&plaintext),
        "the file must never hold the token: {on_disk}"
    );
    let audit_on_disk =
        serde_json::to_string(&audit_lines(&fixture)).expect("the audit serializes");
    assert!(
        !audit_on_disk.contains(&plaintext),
        "no audit line carries the token: {audit_on_disk}"
    );
    assert!(
        audit_lines(&fixture)
            .iter()
            .any(|line| line["kind"] == json!("token") && line["device_id"] == json!(device_id)),
        "the mint is an audited operator action"
    );

    // Newest first, and it survives a restart.
    fixture.advance_ms(1_000);
    let (status, second) = fixture
        .create_token(&session, &device_id, "desktop", &["files.read"], true)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{second}");
    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(list[0]["id"], second["id"], "newest first: {list}");
    assert_eq!(list[1]["id"], json!(id));

    let restarted = fixture.restart();
    let session = authenticate_on(&restarted).await;
    let (status, list) = send(restarted.router(), get("/tokens", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        list.as_array().expect("a list").len(),
        2,
        "a restart still lists the tokens: {list}"
    );
}

/// Rotation is one replacement: the old secret is refused at once, the new one reaches the same
/// device with the same scope, and the answer is the only place the new secret appears.
#[tokio::test]
async fn a_rotated_token_kills_the_old_one_and_keeps_the_scope() {
    let fixture = Fixture::new("token-rotate");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb8)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(
            &session,
            &device_id,
            "laptop-dsh",
            &["files.read", "memory.search"],
            true,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let old_plaintext = created["token"]
        .as_str()
        .expect("the create response carries the token")
        .to_owned();
    let old_id = created["id"].as_str().expect("an id").to_owned();

    fixture.advance_ms(5_000);
    let rotated_at = fixture.now_ms();
    let (status, rotated) = fixture.rotate_token(&session, &old_id).await;

    assert_eq!(status, StatusCode::CREATED, "{rotated}");
    let plaintext = rotated["token"]
        .as_str()
        .expect("the rotate response carries the new token")
        .to_owned();
    let id = rotated["id"].as_str().expect("the new id").to_owned();
    assert!(plaintext.starts_with("srm_"), "{plaintext}");
    assert_eq!(plaintext.len(), 68, "srm_ plus 64 hex: {plaintext}");
    assert_ne!(plaintext, old_plaintext, "a rotation mints a new secret");
    assert_ne!(id, old_id, "a rotation mints a new id");
    assert_eq!(rotated["name"], created["name"], "the name is kept");
    assert_eq!(
        rotated["device_id"], created["device_id"],
        "the device is kept"
    );
    assert_eq!(rotated["tools"], created["tools"], "the tools are kept");
    assert_eq!(
        rotated["allow_destructive"], created["allow_destructive"],
        "the destructive consent is kept"
    );
    assert_eq!(
        rotated["created_at_ms"],
        json!(rotated_at),
        "the new record is created now"
    );
    assert!(
        rotated.get("last_used_ms").is_none(),
        "the new record has never been used: {rotated}"
    );
    let mut rotated_fields: Vec<&String> = rotated
        .as_object()
        .expect("the rotate answer is an object")
        .keys()
        .collect();
    let mut created_fields: Vec<&String> = created
        .as_object()
        .expect("the create answer is an object")
        .keys()
        .collect();
    rotated_fields.sort();
    created_fields.sort();
    assert_eq!(
        rotated_fields, created_fields,
        "rotation answers in the create shape"
    );

    let (status, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let list = list.as_array().expect("a list");
    assert_eq!(
        list.len(),
        1,
        "rotation replaced the record instead of adding one: {list:?}"
    );
    assert_eq!(list[0]["id"], json!(id));
    assert!(
        list[0].get("token").is_none() && list[0].get("hash").is_none(),
        "the list stays metadata only: {}",
        list[0]
    );

    let (status, body) = send(
        fixture.app(),
        post_token(&device_id, &old_plaintext, ping_request()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "the old token is dead at once: {body}"
    );
    assert_eq!(body["error"], json!("unauthorized"));
    assert!(
        body["message"]
            .as_str()
            .expect("a reason")
            .contains("not one this console issued, or it was revoked"),
        "the old secret reads as a revoked token: {body}"
    );

    let request = json!({ "jsonrpc": "2.0", "id": 31, "method": "tools/list" });
    let http = send(
        fixture.app(),
        post_token(&device_id, &plaintext, request.clone()),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], request);
        let token = &frame["token"];
        assert!(
            token["token_id"].as_str().is_some(),
            "the frame carries a token scope"
        );
        assert_eq!(
            token["scopes"],
            json!(["files.read", "memory.search"]),
            "the new token keeps the same tools"
        );
        assert_eq!(
            token["allow_destructive"],
            json!(true),
            "the new token keeps the destructive consent"
        );
        answer(
            &mut device,
            &frame,
            json!({ "jsonrpc": "2.0", "id": 31, "result": { "tools": [] } }),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "the new token works: {body}");

    let on_disk = fs::read_to_string(fixture.config.data.join("tokens.json"))
        .expect("the tokens file is readable");
    let old_hash = hex_encode(&Sha256::digest(old_plaintext.as_bytes()));
    let new_hash = hex_encode(&Sha256::digest(plaintext.as_bytes()));
    assert!(
        !on_disk.contains(&old_hash),
        "the old hash is gone from the file: {on_disk}"
    );
    assert!(
        on_disk.contains(&new_hash),
        "the new hash is on disk: {on_disk}"
    );
    assert!(
        !on_disk.contains(&plaintext) && !on_disk.contains(&old_plaintext),
        "the file never holds a secret: {on_disk}"
    );
    let records: Vec<Value> = serde_json::from_str(&on_disk).expect("the file is a JSON list");
    assert_eq!(records.len(), 1, "one record after rotation: {records:?}");
    assert_eq!(records[0]["id"], json!(id));

    let audit = audit_text(&fixture);
    assert!(
        !audit.contains(&plaintext) && !audit.contains(&old_plaintext),
        "no audit line carries either secret: {audit}"
    );
}

/// A rotation reads as a creation and a revocation in the audit: the replacement's consent and the
/// old record's withdrawal, both naming the device.
#[tokio::test]
async fn a_rotation_is_audited_as_a_creation_and_a_revocation() {
    let fixture = Fixture::new("token-rotate-audit");
    let (device_id, _token) = fixture.register(&signing_key(0xb9)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_id, "laptop-dsh", &["files.write"], true)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().expect("an id").to_owned();

    fixture.advance_ms(1_000);
    let (status, rotated) = fixture.rotate_token(&session, &id).await;
    assert_eq!(status, StatusCode::CREATED, "{rotated}");

    let lines = audit_lines(&fixture);
    let token_lines: Vec<&Value> = lines
        .iter()
        .filter(|line| line["kind"] == json!("token"))
        .collect();
    assert_eq!(
        token_lines.len(),
        2,
        "the mint and the rotation are both creations: {lines:?}"
    );
    let replacement = token_lines[1];
    assert_eq!(replacement["device_id"], json!(device_id));
    assert_eq!(
        replacement["detail"],
        json!("allow_destructive=true"),
        "the replacement's consent is recorded: {replacement}"
    );
    assert_eq!(replacement["status"], json!(201));

    let revocations: Vec<&Value> = lines
        .iter()
        .filter(|line| line["kind"] == json!("token_revoke"))
        .collect();
    assert_eq!(
        revocations.len(),
        1,
        "the old record is revoked in the same story: {lines:?}"
    );
    assert_eq!(revocations[0]["device_id"], json!(device_id));
    assert_eq!(revocations[0]["detail"], json!("rotated"));
    assert_eq!(revocations[0]["status"], json!(201));
    assert!(
        !audit_text(&fixture).contains("srm_"),
        "the audit never carries the secret"
    );
}

/// Rotating an id the console does not hold is the same typed 404 as revoking one.
#[tokio::test]
async fn rotating_an_unknown_token_is_404() {
    let fixture = Fixture::new("token-rotate-404");
    let session = fixture.authenticate().await;

    let (status, body) = fixture.rotate_token(&session, &"ee".repeat(32)).await;

    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body, json!({ "error": "no_such_token" }));
}

//! service-name routing over registered devices.

use crate::common::{
    aggregate_call, aggregate_request, aggregate_token_for, answer, audit_lines, connected_device,
    fleet_row, fleet_services, next_json, open_channel, post_json_bearer, present_device,
    register_services, send, signing_key, wait_for_services, Fixture, TestServer,
};
use axum::http::StatusCode;
use futures_util::SinkExt;
use futures_util::StreamExt;
use serde_json::json;
use serde_json::Value;
use std::fs;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message as WsMessage;

/// **REGISTER ON THE CHANNEL, FORGET WITH IT.** The device's own frame fills the console's service
/// directory, a malformed one is refused whole, a replacement channel is the only claim, and a
/// dropped socket takes the names with it. An older device that sends no section stays readable.
#[tokio::test]
async fn a_device_registers_services_on_its_channel_and_they_leave_with_it() {
    let fixture = Fixture::new("services-lifecycle");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token, mut device) =
        present_device(&fixture, &server, &signing_key(0x7e)).await;
    let session = fixture.authenticate().await;

    // An older device sends no section: the row is the same row, with nothing invented.
    assert_eq!(fleet_services(&fixture, &session, &device_id).await, None);

    device
        .send(WsMessage::Text(
            json!({ "services": { "v": 1, "names": ["browser", "files"] } }).to_string(),
        ))
        .await
        .expect("the registration is sent");
    assert_eq!(
        wait_for_services(&fixture, &session, &device_id, Some(&["browser", "files"])).await,
        Some(vec!["browser".to_owned(), "files".to_owned()])
    );

    // One malformed name refuses the whole registration. The marker host frame is processed
    // after it on the same socket, so waiting for the marker proves the refusal was handled.
    device
        .send(WsMessage::Text(
            json!({ "services": { "v": 1, "names": ["browser", "Nope"] } }).to_string(),
        ))
        .await
        .expect("the malformed registration is sent");
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "marker" } }).to_string(),
        ))
        .await
        .expect("the marker frame is sent");
    for _ in 0..100 {
        let row = fleet_row(fixture.app(), &session, &device_id).await;
        if row.pointer("/host/machine") == Some(&json!("marker")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        fleet_services(&fixture, &session, &device_id).await,
        Some(vec!["browser".to_owned(), "files".to_owned()]),
        "a malformed registration changes nothing"
    );

    // A replacement channel is the device's only claim: what it registers replaces the old set.
    let mut second = open_channel(&server, &device_id, &token)
        .await
        .expect("the replacement channel");
    let subscribe = tokio::time::timeout(Duration::from_secs(2), second.next())
        .await
        .expect("the channel subscribes to the journal")
        .expect("the socket stays open")
        .expect("a websocket message");
    assert!(matches!(&subscribe, WsMessage::Text(text) if text.as_str().contains("\"events\"")));
    second
        .send(WsMessage::Text(
            json!({ "services": { "v": 1, "names": ["terminal"] } }).to_string(),
        ))
        .await
        .expect("the replacement registration is sent");
    assert_eq!(
        wait_for_services(&fixture, &session, &device_id, Some(&["terminal"])).await,
        Some(vec!["terminal".to_owned()]),
        "the replacement's claim is the whole set"
    );

    drop(second);
    assert_eq!(
        wait_for_services(&fixture, &session, &device_id, None).await,
        None,
        "a closed channel serves nothing"
    );
}

/// **A SERVICE NAME IS A ROUTE, NOT A GUESS.** An aggregate token's `device` argument may name a
/// service: exactly one machine in scope offering it is that machine, several are refused with the
/// candidates named, and none is the unknown-device refusal.
#[tokio::test]
async fn an_aggregate_device_argument_routes_a_service_name() {
    let fixture = Fixture::new("aggregate-service-route");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xd1)).await;
    let (b, _tb, mut db) = connected_device(&fixture, &server, &signing_key(0xd2)).await;
    let session = fixture.authenticate().await;

    // Only A offers `files` at first.
    da.send(WsMessage::Text(
        json!({ "services": { "v": 1, "names": ["files"] } }).to_string(),
    ))
    .await
    .expect("the registration is sent");
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    let (token_id, token) =
        aggregate_token_for(&fixture, &session, &[a.clone(), b.clone()], &["files.read"]).await;

    // One machine offers it: the call is forwarded to A and the device never sees `device`.
    let http = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 7, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "routed", "device": "files"}}
            }),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut da).await;
        assert_eq!(frame["mcp"]["params"]["arguments"]["path"], json!("routed"));
        assert!(frame["mcp"]["params"]["arguments"].get("device").is_none());
        answer(
            &mut da,
            &frame,
            json!({"jsonrpc": "2.0", "id": 7, "result": {"content": [{"type": "text", "text": "ok"}]}}),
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
        "the routed call is audited on the machine that served it: {audit:?}"
    );

    // B registers the same name: the argument is ambiguous, refused, and names both candidates.
    db.send(WsMessage::Text(
        json!({ "services": { "v": 1, "names": ["files"] } }).to_string(),
    ))
    .await
    .expect("the second registration is sent");
    wait_for_services(&fixture, &session, &b, Some(&["files"])).await;
    let (status, body) = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 8, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "routed", "device": "files"}}
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let message = body["error"]["message"].as_str().expect("a reason");
    assert!(
        message.contains("ambiguous") && message.contains(&a) && message.contains(&b),
        "an ambiguous service names its bounded candidates: {message}"
    );

    // A name nobody registered stays the unknown-device refusal, not a scope refusal.
    let (status, body) = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 9, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "routed", "device": "terminal"}}
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("unknown device")),
        "{body}"
    );
}

/// **A URI IS A SPELLING, NOT A NEW ROUTE.** `mcp://<service>` resolves exactly like the bare
/// service name - one holder is that machine, the argument is stripped before forwarding - and it
/// never falls back to the id/name paths, even when its authority is a device id.
#[tokio::test]
async fn a_service_uri_routes_to_the_one_machine_offering_it() {
    let fixture = Fixture::new("aggregate-service-uri-route");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xe1)).await;
    let (b, _tb, mut db) = connected_device(&fixture, &server, &signing_key(0xe2)).await;
    let session = fixture.authenticate().await;
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    register_services(&mut db, &["terminal"]).await;
    wait_for_services(&fixture, &session, &b, Some(&["terminal"])).await;
    let (token_id, token) =
        aggregate_token_for(&fixture, &session, &[a.clone(), b.clone()], &["files.read"]).await;

    // The canonical spelling and a case-insensitive scheme both reach A; the device never sees
    // the `device` argument.
    for (id, device) in [(7u64, "mcp://files"), (8, "MCP://files")] {
        let http = send(fixture.app(), aggregate_call(&token, id, device));
        let device_side = async {
            let frame = next_json(&mut da).await;
            assert_eq!(frame["mcp"]["params"]["arguments"]["path"], json!("routed"));
            assert!(frame["mcp"]["params"]["arguments"].get("device").is_none());
            answer(
                &mut da,
                &frame,
                json!({"content": [{"type": "text", "text": "ok"}]}),
            )
            .await;
        };
        let ((status, body), ()) = tokio::join!(http, device_side);
        assert_eq!(status, StatusCode::OK, "{device}: {body}");
    }

    // The bare name keeps the legacy path to the same machine.
    let http = send(fixture.app(), aggregate_call(&token, 9, "files"));
    let device_side = async {
        let frame = next_json(&mut da).await;
        answer(
            &mut da,
            &frame,
            json!({"content": [{"type": "text", "text": "ok"}]}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");

    // A device id is not a service: the URI authority is looked up in the directory only.
    let (status, body) = send(
        fixture.app(),
        aggregate_call(&token, 10, &format!("mcp://{a}")),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"]["data"]["service"]["name"], json!(a));

    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("mcp")
            && line["device_id"] == json!(a)
            && line["token_id"] == json!(token_id)),
        "the routed calls are audited on the machine that served them: {audit:?}"
    );
}

/// Several machines in scope offering one service are never resolved by order, and a URI refusal
/// carries the versioned `ServiceRef` beside the bounded candidates.
#[tokio::test]
async fn a_service_uri_offered_by_several_machines_is_ambiguous_and_bounded() {
    let fixture = Fixture::new("aggregate-service-uri-ambiguous");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xe3)).await;
    let (b, _tb, mut db) = connected_device(&fixture, &server, &signing_key(0xe4)).await;
    let session = fixture.authenticate().await;
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    register_services(&mut db, &["files"]).await;
    wait_for_services(&fixture, &session, &b, Some(&["files"])).await;
    let (_, token) =
        aggregate_token_for(&fixture, &session, &[a.clone(), b.clone()], &["files.read"]).await;

    let (status, body) = send(fixture.app(), aggregate_call(&token, 8, "mcp://files")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], json!(-32001));
    assert_eq!(body["error"]["data"]["device"], json!("mcp://files"));
    assert_eq!(
        body["error"]["data"]["service"],
        json!({ "v": 1, "scheme": "mcp", "name": "files" })
    );
    assert_eq!(
        body["error"]["data"]["next"]["action"],
        json!("use_machine_id")
    );
    let message = body["error"]["message"].as_str().expect("a reason");
    assert!(
        message.contains("ambiguous") && message.contains(&a) && message.contains(&b),
        "an ambiguous service URI names its bounded candidates: {message}"
    );
}

/// A URI that names no service is the unknown-device refusal, and a holder that goes offline
/// leaves the directory exactly as the bare name does - no new offline answer is invented.
#[tokio::test]
async fn a_service_uri_names_no_machine_when_nobody_offers_it() {
    let fixture = Fixture::new("aggregate-service-uri-unknown");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xe5)).await;
    let (b, _tb, _db) = connected_device(&fixture, &server, &signing_key(0xe6)).await;
    let session = fixture.authenticate().await;
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    let (_, token) =
        aggregate_token_for(&fixture, &session, &[a.clone(), b.clone()], &["files.read"]).await;

    let (status, body) = send(fixture.app(), aggregate_call(&token, 9, "mcp://terminal")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"]["code"], json!(-32602));
    assert_eq!(body["error"]["data"]["device"], json!("mcp://terminal"));
    assert_eq!(
        body["error"]["data"]["service"],
        json!({ "v": 1, "scheme": "mcp", "name": "terminal" })
    );
    assert!(
        body["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("unknown device")),
        "{body}"
    );

    drop(da);
    wait_for_services(&fixture, &session, &a, None).await;
    let (status, body) = send(fixture.app(), aggregate_call(&token, 10, "mcp://files")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// **THE SCHEME BELONGS TO A DOOR.** At the MCP door `panel://` is a 400 that names the panel
/// door, and a `://` value that does not parse is a URI refusal, never a device lookup.
#[tokio::test]
async fn a_panel_uri_at_the_mcp_door_is_refused_with_the_door_that_serves_it() {
    let fixture = Fixture::new("aggregate-service-uri-door");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, _da) = connected_device(&fixture, &server, &signing_key(0xe7)).await;
    let session = fixture.authenticate().await;
    let (_, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;

    let panel = format!("panel://{a}");
    let (status, body) = send(fixture.app(), aggregate_call(&token, 11, &panel)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"]["code"], json!(-32602));
    let message = body["error"]["message"].as_str().expect("a reason");
    assert!(
        message.contains("panel://")
            && message.contains("mcp://")
            && message.contains("device panel"),
        "the wrong-door refusal names the door that serves it: {message}"
    );
    assert_eq!(body["error"]["data"]["device"], json!(panel));
    assert_eq!(
        body["error"]["data"]["service"],
        json!({ "v": 1, "scheme": "panel", "name": a })
    );

    // Each malformed marker value is a 400 about the URI, with the value as sent and no
    // `service` member: nothing parsed.
    for (id, device) in [
        (12u64, "http://files"),
        (13, "mcp://"),
        (14, "mcp://files/read"),
    ] {
        let (status, body) = send(fixture.app(), aggregate_call(&token, id, device)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{device}: {body}");
        assert_eq!(body["error"]["code"], json!(-32602), "{device}");
        assert_eq!(body["error"]["data"]["device"], json!(device), "{device}");
        assert!(
            body["error"]["data"].get("service").is_none(),
            "{device}: {body}"
        );
    }
}

/// **A URI IS A SPELLING, NOT A CREDENTIAL.** The token's allow-list still decides which holders
/// count: an out-of-scope machine offering the name is the unknown refusal (never a hint), and a
/// service held by an allowed machine resolves even when another machine also offers it.
#[tokio::test]
async fn a_service_uri_adds_no_reach_beyond_the_tokens_allow_list() {
    let fixture = Fixture::new("aggregate-service-uri-scope");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xe8)).await;
    let (b, _tb, mut db) = connected_device(&fixture, &server, &signing_key(0xe9)).await;
    let session = fixture.authenticate().await;
    register_services(&mut db, &["files"]).await;
    wait_for_services(&fixture, &session, &b, Some(&["files"])).await;
    // A is the token's only device; B is registered in the workspace but not in scope.
    let (_, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;

    let (status, body) = send(fixture.app(), aggregate_call(&token, 15, "mcp://files")).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "an out-of-scope holder is not a hint: {body}"
    );
    let message = body["error"]["message"].as_str().expect("a reason");
    assert!(
        !message.contains(&b),
        "the refusal names no machine outside the token: {message}"
    );
    assert_eq!(body["error"]["data"]["service"]["name"], json!("files"));

    // A offers the same name: the allowed holder wins, and the other machine is not ambiguous.
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    let http = send(fixture.app(), aggregate_call(&token, 16, "mcp://files"));
    let device_side = async {
        let frame = next_json(&mut da).await;
        answer(
            &mut da,
            &frame,
            json!({"content": [{"type": "text", "text": "ok"}]}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// **NOTHING OUTSIDE THE CALLER'S WORKSPACE IS NAMED.** A registry row owned by another
/// workspace is not a holder and not a hint: a URI that resolves nothing answers exactly like an
/// unknown name, and the refusal carries neither that machine's id nor its workspace's.
#[tokio::test]
async fn a_service_uri_never_names_another_workspaces_machine() {
    let mut fixture = Fixture::new("aggregate-service-uri-foreign");
    let session = fixture.authenticate().await;
    let (a, ta) = fixture.register(&signing_key(0xeb)).await;
    let (b, _tb) = fixture.register(&signing_key(0xec)).await;
    let (_, token) =
        aggregate_token_for(&fixture, &session, &[a.clone(), b.clone()], &["files.read"]).await;

    // Move B's row to another workspace, as an external registry edit would: the token still
    // lists B, but the registry no longer serves B to this workspace.
    let path = fixture.config.data.join("devices.json");
    let foreign = "f0".repeat(16);
    let rows: Vec<Value> =
        serde_json::from_slice(&fs::read(&path).expect("the registry is readable"))
            .expect("the registry is JSON");
    let rows: Vec<Value> = rows
        .into_iter()
        .map(|mut row| {
            if row["id"] == json!(b) {
                row["owner"] = json!(foreign);
            }
            row
        })
        .collect();
    assert_eq!(rows.len(), 2, "both rows are kept");
    fs::write(
        &path,
        serde_json::to_vec(&rows).expect("the registry serializes"),
    )
    .expect("the registry is writable");
    fixture.console = fixture.restart();

    let server = TestServer::start(&fixture.console).await;
    let mut da = open_channel(&server, &a, &ta)
        .await
        .expect("the device channel");
    tokio::task::yield_now().await;
    let first = tokio::time::timeout(Duration::from_secs(2), da.next())
        .await
        .expect("the channel subscribes to the journal")
        .expect("the socket stays open")
        .expect("a websocket message");
    assert!(
        matches!(&first, WsMessage::Text(text) if text.as_str().contains("\"events\"")),
        "the first frame is the journal subscription: {first:?}"
    );
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;

    // `files` routes to A; a name nobody here offers is unknown, and neither answer names B.
    let http = send(fixture.app(), aggregate_call(&token, 19, "mcp://files"));
    let device_side = async {
        let frame = next_json(&mut da).await;
        answer(
            &mut da,
            &frame,
            json!({"content": [{"type": "text", "text": "ok"}]}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, body) = send(fixture.app(), aggregate_call(&token, 20, "mcp://terminal")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let rendered = body.to_string();
    assert!(
        !rendered.contains(&b),
        "the foreign machine is not named: {rendered}"
    );
    assert!(
        !rendered.contains(&foreign),
        "its workspace is not named: {rendered}"
    );
}

/// The workspace profile is checked on the device a URI resolved to, exactly as for a bare name:
/// `strict` refuses it until the workspace grants that device.
#[tokio::test]
async fn a_service_uri_is_still_checked_by_the_workspace_policy() {
    let fixture = Fixture::new("aggregate-service-uri-policy");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xea)).await;
    let session = fixture.authenticate().await;
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    let (_, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;

    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/workspace/policy", &session, json!({ "policy": "strict" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, body) = send(fixture.app(), aggregate_call(&token, 17, "mcp://files")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], json!(-32001));

    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/workspace/grants", &session, json!({ "device_id": a })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let http = send(fixture.app(), aggregate_call(&token, 18, "mcp://files"));
    let device_side = async {
        let frame = next_json(&mut da).await;
        answer(
            &mut da,
            &frame,
            json!({"content": [{"type": "text", "text": "ok"}]}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
}

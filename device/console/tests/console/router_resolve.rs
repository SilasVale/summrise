//! router resolve: workspace-scoped service routing.

use crate::revocation::{seed_revoked_snapshot, stored_revocations};
use crate::common::{
    aggregate_call, aggregate_request, aggregate_token_for, answer, audit_lines, connected_device,
    frame_tool, get, next_json, next_json_raw, open_channel, ping_request, post_json_bearer,
    post_token, register_services, router_env, send, signing_key, wait_for_services, DeviceSocket,
    Fixture, TestServer, START_MS,
};
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use futures_util::StreamExt;
use serde_json::json;
use serde_json::Value;
use std::fs;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message as WsMessage;

/// **ROUTER WIRE, NOT A NEW DOOR.** The resolver is a library seam: it reads the caller's
/// workspace, never a workspace named in the request, and never names anything outside it.
#[tokio::test]
async fn a_router_resolve_answers_only_inside_the_callers_workspace() {
    use summrise_console::router::ResolveRefusal;
    use summrise_protocol::{
        Resolution, ResolveRequest, ResolveRequestV1, ServiceName, ServiceRef, UriScheme,
    };

    let mut fixture = Fixture::new("router-foreign");
    let (a, ta) = fixture.register(&signing_key(0xeb)).await;

    // A foreign row, as an external registry edit would write it: it carries a name and a token
    // hash, but the console's workspace no longer owns it.
    let path = fixture.config.data.join("devices.json");
    let mut rows: Vec<Value> =
        serde_json::from_slice(&fs::read(&path).expect("the registry is readable"))
            .expect("the registry is JSON");
    let foreign = "f0".repeat(16);
    let foreign_id = "bb".repeat(32);
    rows.push(json!({
        "id": foreign_id,
        "public_key": foreign_id.clone(),
        "name": "foreign-only",
        "registered_at_ms": START_MS,
        "last_seen_ms": START_MS,
        "owner": foreign,
        "token_hash": "00".repeat(32)
    }));
    fs::write(
        &path,
        serde_json::to_vec(&rows).expect("the registry serializes"),
    )
    .expect("the registry is writable");
    fixture.console = fixture.restart();

    // Register `files` on A's live channel: foreign rows never populate this directory.
    let server = TestServer::start(&fixture.console).await;
    let mut da = open_channel(&server, &a, &ta)
        .await
        .expect("the device channel");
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
    let session = fixture.authenticate().await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;

    let request = |service: &str| {
        ResolveRequest::V1(ResolveRequestV1::new(ServiceRef::new(
            UriScheme::Mcp,
            ServiceName::parse(service).expect("a service name"),
        )))
    };
    let allowed = [a.clone(), foreign_id.clone()];
    let reply = fixture
        .console
        .resolve_service(&request("files"), &allowed, 1)
        .expect("the local holder resolves");
    assert_eq!(reply.resolution, Resolution::Resolved);
    assert_eq!(reply.device.as_deref(), Some(a.as_str()));
    assert_eq!(reply.holders.len(), 1, "the foreign row is not a holder");
    assert!(reply.holders[0].online);

    let reply = fixture
        .console
        .resolve_service(&request("foreign-only"), &allowed, 1)
        .expect("a name only the foreign workspace holds is unknown here");
    assert_eq!(reply.resolution, Resolution::Unknown);
    let rendered = serde_json::to_string(&reply).expect("the reply serializes");
    assert!(
        !rendered.contains(&foreign_id),
        "no foreign machine is named"
    );
    assert!(
        !rendered.contains(&foreign),
        "no foreign workspace is named"
    );
    assert!(
        !rendered.contains("foreign-only"),
        "no foreign label is named"
    );
    assert_eq!(
        fixture
            .console
            .resolve_service(&request("files"), &allowed, 2)
            .expect_err("a future credential epoch is refused"),
        ResolveRefusal::StaleEpoch
    );
}

/// The legacy bare-name read survives for one release: no version, no epoch claim, today's path.
#[tokio::test]
async fn a_router_resolve_refuses_a_stale_epoch_and_dual_reads_a_bare_name() {
    use summrise_console::router::ResolveRefusal;
    use summrise_protocol::{ResolveRequest, ServiceName, ServiceRef, UriScheme};

    let mut fixture = Fixture::new("router-epoch");
    let (a, _ta) = fixture.register(&signing_key(0xec)).await;

    let path = fixture.config.data.join("workspace.json");
    let mut workspace: Value =
        serde_json::from_slice(&fs::read(&path).expect("the workspace is readable"))
            .expect("the workspace is JSON");
    workspace["grant_epoch"] = json!(2);
    fs::write(
        &path,
        serde_json::to_vec(&workspace).expect("the workspace serializes"),
    )
    .expect("the workspace is writable");
    fixture.console = fixture.restart();

    let request = ResolveRequest::V1(summrise_protocol::ResolveRequestV1::new(ServiceRef::new(
        UriScheme::Mcp,
        ServiceName::parse("files").expect("a service name"),
    )));
    assert_eq!(
        fixture
            .console
            .resolve_service(&request, std::slice::from_ref(&a), 1)
            .expect_err("a credential minted at the old epoch is stale"),
        ResolveRefusal::StaleEpoch
    );

    // A bare string is the pre-version spelling of the same device id; epoch 0 is no claim.
    let legacy: ResolveRequest =
        serde_json::from_value(json!(a.clone())).expect("a bare legacy request");
    let reply = fixture
        .console
        .resolve_service(&legacy, std::slice::from_ref(&a), 0)
        .expect("a bare id without an epoch is the legacy dual-read");
    assert_eq!(reply.device.as_deref(), Some(a.as_str()));
}

/// One request's answer and the audit rows it wrote. `ts_ms` is the only field that differs
/// between two runs of the same request, so it is dropped before comparing.
async fn answered(fixture: &Fixture, request: Request<Body>) -> ((StatusCode, Value), Vec<Value>) {
    let before = audit_lines(fixture).len();
    let (status, body) = send(fixture.app(), request).await;
    let rows = audit_lines(fixture)[before..]
        .iter()
        .map(|row| {
            let mut row = row.clone();
            row.as_object_mut().expect("an audit row").remove("ts_ms");
            row
        })
        .collect();
    ((status, body), rows)
}

/// **THE FLAG OFF IS TODAY'S DOOR.** Every URI answer the inline arm can give is captured with the
/// flag off, then the same request is replayed with the flag on: the body and the audit row must
/// match exactly. The one deliberate difference (§3: `OutOfScope` keeps the unknown wire answer but
/// its row names the scope) belongs to the routing test below.
#[tokio::test]
async fn the_flag_off_door_is_byte_identical_to_today() {
    let env = router_env();
    let fixture = Fixture::new("router-door-flag-off");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xf1)).await;
    let (b, _tb, mut db) = connected_device(&fixture, &server, &signing_key(0xf2)).await;
    let session = fixture.authenticate().await;
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    register_services(&mut db, &["files"]).await;
    wait_for_services(&fixture, &session, &b, Some(&["files"])).await;
    // Sorted ids: the inline arm lists candidates in token order, the router in id order, so a
    // sorted token makes the two orders the same and the comparison is about the answer.
    let mut ids = vec![a.clone(), b.clone()];
    ids.sort();
    let (_, token) = aggregate_token_for(&fixture, &session, &ids, &["files.read"]).await;
    // The token's scope is the ambiguity; this one reaches only A, so the profile decides it.
    let (_, single) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;
    // Strict with no grant: the one resolved device is refused by the workspace profile.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/workspace/policy", &session, json!({ "policy": "strict" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let request = |label: &str, id: u64| match label {
        "ambiguous" => aggregate_call(&token, id, "mcp://files"),
        "unknown" => aggregate_call(&token, id, "mcp://terminal"),
        "panel" => aggregate_call(&token, id, &format!("panel://{a}")),
        "malformed" => aggregate_call(&token, id, "mcp://"),
        "id-is-not-a-service" => aggregate_call(&token, id, &format!("mcp://{a}")),
        "policy-denied" => aggregate_call(&single, id, "mcp://files"),
        other => panic!("unknown case {other}"),
    };
    let labels = [
        "ambiguous",
        "unknown",
        "panel",
        "malformed",
        "id-is-not-a-service",
        "policy-denied",
    ];

    env.set(false);
    let mut off = Vec::new();
    for (index, label) in labels.iter().enumerate() {
        off.push((
            *label,
            answered(&fixture, request(label, 40 + index as u64)).await,
        ));
    }

    env.set(true);
    for (label, expected) in off {
        let index = labels
            .iter()
            .position(|candidate| candidate == &label)
            .expect("a known label");
        let actual = answered(&fixture, request(label, 40 + index as u64)).await;
        assert_eq!(
            expected, actual,
            "{label}: the flag must not change this answer or its row"
        );
    }
}

/// **A URI ARGUMENT IS THE V1 REQUEST THE DOOR BUILDS.** With the flag on, a parsed `mcp://`
/// argument drives `route()` exactly once: the holder is forwarded to, a holder outside the token
/// keeps the unknown wire answer but names the scope in the operator's row, and caller-supplied
/// JSON is never read as the resolve target.
#[tokio::test]
async fn a_resolve_request_v1_drives_the_aggregate_door() {
    let env = router_env();
    env.set(true);
    let fixture = Fixture::new("router-door-routes");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xf3)).await;
    let (b, _tb, mut db) = connected_device(&fixture, &server, &signing_key(0xf4)).await;
    let session = fixture.authenticate().await;
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    register_services(&mut db, &["terminal"]).await;
    wait_for_services(&fixture, &session, &b, Some(&["terminal"])).await;
    let (_, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;

    // One holder in scope: routed to it, and the argument is stripped before forwarding.
    let http = send(fixture.app(), aggregate_call(&token, 51, "mcp://files"));
    let device_side = async {
        let frame = next_json(&mut da).await;
        assert!(
            frame["mcp"]["params"]["arguments"].get("device").is_none(),
            "the device never sees the argument: {frame}"
        );
        answer(
            &mut da,
            &frame,
            json!({"content": [{"type": "text", "text": "ok"}]}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");

    // B holds `terminal` but the token does not reach it. The inline arm would say unknown; the
    // router knows the holder exists in this workspace, so only the operator's row differs.
    let (status, body) = send(fixture.app(), aggregate_call(&token, 52, "mcp://terminal")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"]["code"], json!(-32602));
    assert!(
        body["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("unknown device")),
        "{body}"
    );
    assert!(
        !body.to_string().contains(&b),
        "an out-of-scope holder is never named on the wire: {body}"
    );
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("denied")
            && line["device_id"] == json!("mcp://terminal")
            && line["detail"] == json!("device_not_permitted")),
        "the operator's row names the scope: {audit:?}"
    );

    // The request is built at the door: a caller-supplied `service` member is forwarded to the
    // device as an ordinary argument, never read as the resolve target.
    let http = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 53, "method": "tools/call",
                "params": {
                    "name": "files.read",
                    "arguments": {
                        "device": "mcp://files",
                        "service": {"v": 1, "scheme": "mcp", "name": "terminal"}
                    }
                }
            }),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut da).await;
        assert_eq!(
            frame["mcp"]["params"]["arguments"]["service"]["name"],
            json!("terminal"),
            "the caller's member is data, not a route: {frame}"
        );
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

/// **A ROUTER REFUSAL IS ONE CONSOLE ROW AND NO DEVICE CALL.** The ambiguous service is decided
/// before any forward: the audit gains exactly one denial, and neither device receives a frame.
#[tokio::test]
async fn a_router_refusal_writes_one_console_row_and_no_device_row() {
    let env = router_env();
    env.set(true);
    let fixture = Fixture::new("router-door-refusal-rows");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xf5)).await;
    let (b, _tb, mut db) = connected_device(&fixture, &server, &signing_key(0xf6)).await;
    let session = fixture.authenticate().await;
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    register_services(&mut db, &["files"]).await;
    wait_for_services(&fixture, &session, &b, Some(&["files"])).await;
    let (_, token) =
        aggregate_token_for(&fixture, &session, &[a.clone(), b.clone()], &["files.read"]).await;

    let before = audit_lines(&fixture).len();
    let (status, body) = send(fixture.app(), aggregate_call(&token, 61, "mcp://files")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], json!(-32001));

    let rows: Vec<Value> = audit_lines(&fixture)[before..].to_vec();
    assert_eq!(rows.len(), 1, "exactly one console row: {rows:?}");
    assert_eq!(rows[0]["kind"], json!("denied"));
    assert_eq!(rows[0]["detail"], json!("device_not_permitted"));
    assert_eq!(rows[0]["device_id"], json!("mcp://files"));

    for (label, socket) in [("a", &mut da), ("b", &mut db)] {
        assert!(
            tokio::time::timeout(Duration::from_millis(250), next_json(socket))
                .await
                .is_err(),
            "the refusal reaches no device ({label})"
        );
    }

    // The workspace profile refuses the one device the allow-list left: still one row, no call.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/workspace/policy", &session, json!({ "policy": "strict" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, single) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;
    let before = audit_lines(&fixture).len();
    let (status, body) = send(fixture.app(), aggregate_call(&single, 62, "mcp://files")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], json!(-32001));
    let rows: Vec<Value> = audit_lines(&fixture)[before..].to_vec();
    assert_eq!(rows.len(), 1, "exactly one console row: {rows:?}");
    assert_eq!(rows[0]["detail"], json!("workspace_policy_denied"));
    assert_eq!(rows[0]["device_id"], json!(a));
    for (label, socket) in [("a", &mut da), ("b", &mut db)] {
        assert!(
            tokio::time::timeout(Duration::from_millis(250), next_json(socket))
                .await
                .is_err(),
            "the policy refusal reaches no device ({label})"
        );
    }
}

/// **ONE POLICY PASS, ONE CALL RECORD.** The router already asked the profile; the door's routed
/// arm forwards without asking again. The door-level evidence is one audit row and one device
/// frame; route's own single `permits` call is pinned by `router.rs`'s unit test.
#[tokio::test]
async fn a_resolved_call_reaches_the_device_with_one_policy_pass_and_one_call_record() {
    let env = router_env();
    env.set(true);
    let fixture = Fixture::new("router-door-resolved");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xf7)).await;
    let session = fixture.authenticate().await;
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    let (token_id, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;

    let before = audit_lines(&fixture).len();
    let http = send(fixture.app(), aggregate_call(&token, 71, "mcp://files"));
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

    let rows: Vec<Value> = audit_lines(&fixture)[before..].to_vec();
    assert_eq!(rows.len(), 1, "one call record: {rows:?}");
    assert_eq!(rows[0]["kind"], json!("mcp"));
    assert_eq!(rows[0]["device_id"], json!(a));
    assert_eq!(rows[0]["token_id"], json!(token_id));

    // Only transaction bookkeeping may follow; a second `tools/call` would be a second call.
    let second_call = tokio::time::timeout(Duration::from_millis(250), async {
        loop {
            let frame = next_json_raw(&mut da).await;
            if frame_tool(&frame) == Some("tools/call") {
                return frame;
            }
        }
    })
    .await;
    assert!(
        second_call.is_err(),
        "the call was forwarded once, not twice"
    );
}

/// **THE STANDARD DOOR STAYS ID-ONLY.** `/mcp/:id` serves the machine id in the path; a service
/// name held by that same machine is not an id, so the directory is never consulted for it.
#[tokio::test]
async fn a_standard_mcp_door_never_reads_the_directory() {
    let env = router_env();
    env.set(true);
    let fixture = Fixture::new("router-door-standard");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xf8)).await;
    let session = fixture.authenticate().await;
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    let (status, created) = fixture
        .create_token(&session, &a, "standard", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["token"].as_str().expect("the token").to_owned();

    // The id door serves the machine id in the path.
    let (status, body) = send(fixture.app(), post_token(&a, &token, ping_request())).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The service name that machine holds is still not an id. The token names its machine, so a
    // path that is not that id is a wrong door, refused from the record before anything resolves;
    // the directory is never consulted for it.
    let (status, body) = send(fixture.app(), post_token("files", &token, ping_request())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"], json!("unauthorized"));
    let message = body["message"].as_str().expect("a reason");
    assert!(
        message.contains(&format!("/mcp/{}…", &a[..12])),
        "the refusal names the token's own door: {message}"
    );
}

/// **THE ROUTER IS A `tools/call` COMPONENT.** `/fleet` (the picker's data) and the aggregate
/// `initialize` answer are the same with the flag off and on.
#[tokio::test]
async fn the_fleet_and_picker_answers_are_unchanged() {
    let env = router_env();
    let fixture = Fixture::new("router-door-fleet");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xf9)).await;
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
    let initialize = || {
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {
                    "protocolVersion": "2025-06-18", "capabilities": {},
                    "clientInfo": {"name": "test", "version": "0"}
                }
            }),
        )
    };
    let read = || async {
        let (status, fleet) = send(fixture.app(), get("/fleet", Some(&session))).await;
        assert_eq!(status, StatusCode::OK, "{fleet}");
        let (status, answer) = send(fixture.app(), initialize()).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        (fleet, answer)
    };

    env.set(false);
    let off = read().await;
    env.set(true);
    let on = read().await;
    assert_eq!(off, on, "the flag changes neither the fleet nor the picker");
    assert!(
        on.1["result"]["serverInfo"]["name"].is_string(),
        "the aggregate still initializes: {}",
        on.1
    );
}

// --------------------------------------------------------------------------------------------
// P4-4: the router's acceptance matrix, end to end on one fixture console and stub devices.
// --------------------------------------------------------------------------------------------

/// The next `tools/call` the console forwards, skipping transaction bookkeeping frames.
async fn next_forwarded_call(socket: &mut DeviceSocket) -> Value {
    loop {
        let frame = next_json(socket).await;
        if frame.pointer("/mcp/method").and_then(Value::as_str) == Some("tools/call") {
            return frame;
        }
    }
}

/// One aggregate call the console forwards to `device`: the HTTP answer and the device's one call.
async fn forwarded_call(
    fixture: &Fixture,
    request: Request<Body>,
    device: &mut DeviceSocket,
) -> (StatusCode, Value) {
    let http = send(fixture.app(), request);
    let device_side = async {
        let frame = next_forwarded_call(device).await;
        answer(
            device,
            &frame,
            json!({"content": [{"type": "text", "text": "ok"}], "isError": false}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    (status, body)
}

/// Assert no call reaches `device` in the window; bookkeeping frames are drained, a call fails.
async fn assert_no_forwarded_call(device: &mut DeviceSocket, label: &str) {
    let call = tokio::time::timeout(Duration::from_millis(250), async {
        loop {
            let frame = next_json_raw(device).await;
            if frame.pointer("/mcp/method").and_then(Value::as_str) == Some("tools/call") {
                return frame;
            }
        }
    })
    .await;
    assert!(
        call.is_err(),
        "{label} received a call the router should have stopped: {:?}",
        call.ok()
    );
}

/// **P4-4, THE PHASE END TO END.** One fixture console and two stub devices walk the whole P4
/// story in one test: a v1 URI is resolved through the directory and routed to exactly one
/// device (one call, one console row), the workspace profile can refuse it, ambiguity is a
/// bounded refusal, an offline holder is dropped, and turning the flag off restores the legacy
/// answer byte for byte.
#[tokio::test]
async fn p4_end_to_end_resolve_route_refuse_rollback() {
    let env = router_env();
    let fixture = Fixture::new("p4-acceptance-e2e");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0x91)).await;
    let (b, _tb, mut db) = connected_device(&fixture, &server, &signing_key(0x92)).await;
    let session = fixture.authenticate().await;
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    register_services(&mut db, &["files"]).await;
    wait_for_services(&fixture, &session, &b, Some(&["files"])).await;
    let (_, token_a) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;
    let mut both = vec![a.clone(), b.clone()];
    both.sort();
    let (_, token_ab) = aggregate_token_for(&fixture, &session, &both, &["files.read"]).await;

    // 1. The legacy baseline: flag off, the same URI argument.
    env.set(false);
    let (status, baseline) = forwarded_call(
        &fixture,
        aggregate_call(&token_a, 100, "mcp://files"),
        &mut da,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{baseline}");

    // 2. resolve -> route -> device single pass: flag on, the same request and the same answer.
    env.set(true);
    let before = audit_lines(&fixture).len();
    let (status, routed) = forwarded_call(
        &fixture,
        aggregate_call(&token_a, 100, "mcp://files"),
        &mut da,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{routed}");
    assert_eq!(
        routed, baseline,
        "the router answers what the inline arm answered"
    );
    let rows: Vec<Value> = audit_lines(&fixture)[before..].to_vec();
    assert_eq!(rows.len(), 1, "one console call row: {rows:?}");
    assert_eq!(rows[0]["kind"], json!("mcp"));
    assert_eq!(rows[0]["device_id"], json!(a));

    // 3. The profile refuses the one device the allow-list left: one row, no device call.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/workspace/policy", &session, json!({ "policy": "strict" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let before = audit_lines(&fixture).len();
    let (status, denied) = send(fixture.app(), aggregate_call(&token_a, 101, "mcp://files")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    assert_eq!(denied["error"]["code"], json!(-32001));
    let rows: Vec<Value> = audit_lines(&fixture)[before..].to_vec();
    assert_eq!(rows.len(), 1, "one denial row: {rows:?}");
    assert_eq!(rows[0]["detail"], json!("workspace_policy_denied"));
    assert_eq!(rows[0]["device_id"], json!(a));
    assert_no_forwarded_call(&mut da, "a").await;
    assert_no_forwarded_call(&mut db, "b").await;

    // 4. Ambiguity is bounded: two in-scope holders are both named, and no call is forwarded.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/workspace/policy", &session, json!({ "policy": "open" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let before = audit_lines(&fixture).len();
    let (status, ambiguous) =
        send(fixture.app(), aggregate_call(&token_ab, 102, "mcp://files")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{ambiguous}");
    assert_eq!(ambiguous["error"]["code"], json!(-32001));
    let message = ambiguous["error"]["message"].as_str().expect("a sentence");
    assert!(
        message.contains(&a) && message.contains(&b),
        "both bounded candidates are named: {message}"
    );
    let rows: Vec<Value> = audit_lines(&fixture)[before..].to_vec();
    assert_eq!(rows.len(), 1, "one denial row: {rows:?}");
    assert_eq!(rows[0]["detail"], json!("device_not_permitted"));
    assert_eq!(rows[0]["device_id"], json!("mcp://files"));
    assert_no_forwarded_call(&mut da, "a").await;
    assert_no_forwarded_call(&mut db, "b").await;

    // 5. An offline holder is dropped by the directory: B leaves, the name resolves to A.
    drop(db);
    wait_for_services(&fixture, &session, &b, None).await;
    let (status, after_offline) = forwarded_call(
        &fixture,
        aggregate_call(&token_ab, 103, "mcp://files"),
        &mut da,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{after_offline}");

    // 6. The rollback drill: flag off again, the same request is the legacy answer.
    env.set(false);
    let (status, rolled_back) = forwarded_call(
        &fixture,
        aggregate_call(&token_ab, 103, "mcp://files"),
        &mut da,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rolled_back}");
    assert_eq!(
        rolled_back, after_offline,
        "the flag off restores the legacy answer: nothing to roll back"
    );
    env.set(true);

    // 7. Offline and unknown collapse: no holder left, and a never-existing name answers alike.
    drop(da);
    wait_for_services(&fixture, &session, &a, None).await;
    let (offline_status, offline) =
        send(fixture.app(), aggregate_call(&token_ab, 104, "mcp://files")).await;
    let (unknown_status, unknown) =
        send(fixture.app(), aggregate_call(&token_ab, 104, "mcp://never")).await;
    assert_eq!(offline_status, StatusCode::NOT_FOUND, "{offline}");
    assert_eq!(offline_status, unknown_status, "{unknown}");
    for body in [&offline, &unknown] {
        assert_eq!(body["error"]["code"], json!(-32602));
        assert!(
            body["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("unknown device")),
            "{body}"
        );
        assert!(body["error"]["data"].get("next").is_none(), "{body}");
    }
    // The one difference is the value the caller sent; every device fact is identical (none).
    assert_eq!(offline["error"]["data"]["device"], json!("mcp://files"));
    assert_eq!(unknown["error"]["data"]["device"], json!("mcp://never"));
}

/// **THE AMBIGUITY CAP IS THE DOOR'S, END TO END.** Eleven online holders of one name produce
/// one bounded refusal: ten candidates named, the eleventh not named at all, and no device call.
#[tokio::test]
async fn an_ambiguous_route_names_at_most_ten_candidates() {
    let env = router_env();
    env.set(true);
    let fixture = Fixture::new("p4-acceptance-cap");
    let server = TestServer::start(&fixture.console).await;
    let session = fixture.authenticate().await;
    let mut devices: Vec<(String, DeviceSocket)> = Vec::new();
    for seed in 0u8..11 {
        let (id, _token, mut socket) =
            connected_device(&fixture, &server, &signing_key(0xb0 + seed)).await;
        register_services(&mut socket, &["files"]).await;
        wait_for_services(&fixture, &session, &id, Some(&["files"])).await;
        devices.push((id, socket));
    }
    let ids: Vec<String> = devices.iter().map(|(id, _)| id.clone()).collect();
    let (_, token) = aggregate_token_for(&fixture, &session, &ids, &["files.read"]).await;

    let (status, body) = send(fixture.app(), aggregate_call(&token, 120, "mcp://files")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let message = body["error"]["message"].as_str().expect("a sentence");
    let named: Vec<&String> = ids
        .iter()
        .filter(|id| message.contains(id.as_str()))
        .collect();
    assert_eq!(named.len(), 10, "ten of eleven are named: {message}");
    let omitted: Vec<&String> = ids
        .iter()
        .filter(|id| !message.contains(id.as_str()))
        .collect();
    assert_eq!(
        omitted.len(),
        1,
        "the cap drops exactly the rest: {message}"
    );
    // The refusal is decided before any forward: no device sees a call.
    for (label, socket) in &mut devices {
        assert_no_forwarded_call(socket, label.as_str()).await;
    }
}

/// **A REVOKED HOLDER IS UNKNOWN THROUGH THE ROUTER, ON OR OFF.** The missing flag-on
/// `mcp://` case: the one in-scope holder of `files` is in the signed revocation
/// snapshot, so the routed call answers the unknown-device 404, writes exactly one
/// denial row saying `revoked_peer`, and forwards nothing - with the flag unset (the
/// default-on state), set to `1`, and set to `0` (the inline rollback, same answer).
/// A revoked holder the token does not list is the router's `OutOfScope` arm instead:
/// same 404 wire answer, one row saying `device_not_permitted`, which is also what
/// proves the router took the call (the inline arm would say `unknown_device`).
#[tokio::test]
async fn a_revoked_holder_is_unknown_through_the_router_default_on() {
    let env = router_env();
    let mut fixture = Fixture::new("router-door-revoked-holder");
    let session = fixture.authenticate().await;
    let (victim, victim_token) = fixture.register(&signing_key(0xd3)).await;
    let (other, other_token) = fixture.register(&signing_key(0xd4)).await;
    // The token lists only the victim; `other` stays outside it, revoked or not.
    let (token_id, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&victim),
        &["files.read"],
    )
    .await;

    // Snapshot peers are strictly ascending on the wire; seed them sorted.
    let mut revoked_peers = vec![victim.clone(), other.clone()];
    revoked_peers.sort();
    seed_revoked_snapshot(&mut fixture, &revoked_peers);
    assert_eq!(
        stored_revocations(&fixture)["peers"],
        json!(revoked_peers),
        "the seeded snapshot is the console's list"
    );
    let session = fixture.authenticate().await;
    let server = TestServer::start(&fixture.console).await;
    let mut victim_socket = open_channel(&server, &victim, &victim_token)
        .await
        .expect("the revoked peer's already-registered channel still opens");
    register_services(&mut victim_socket, &["files"]).await;
    wait_for_services(&fixture, &session, &victim, Some(&["files"])).await;
    let mut other_socket = open_channel(&server, &other, &other_token)
        .await
        .expect("the other revoked peer's channel still opens");
    register_services(&mut other_socket, &["terminal"]).await;
    wait_for_services(&fixture, &session, &other, Some(&["terminal"])).await;

    let assert_revoked_row = |fixture: &Fixture, before: usize| {
        let rows: Vec<Value> = audit_lines(fixture)[before..].to_vec();
        assert_eq!(rows.len(), 1, "exactly one console row: {rows:?}");
        assert_eq!(rows[0]["kind"], json!("denied"));
        assert_eq!(rows[0]["detail"], json!("revoked_peer"));
        assert_eq!(rows[0]["device_id"], json!("mcp://files"));
        assert_eq!(rows[0]["token_id"], json!(token_id));
    };

    // Unset is on: `/health` advertises the router, and the revoked holder is unknown.
    std::env::remove_var("SUMMRISE_P4_ROUTER");
    let (status, health) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK, "{health}");
    assert_eq!(
        health["features"]["resolve"],
        json!(1),
        "unset advertises the router: {health}"
    );
    for (label, id) in [("unset", 81u64), ("explicit 1", 82)] {
        if label == "explicit 1" {
            env.set(true);
        }
        let before = audit_lines(&fixture).len();
        let (status, body) = send(fixture.app(), aggregate_call(&token, id, "mcp://files")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{label}: {body}");
        assert_eq!(body["error"]["code"], json!(-32602), "{label}: {body}");
        assert!(
            body["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("unknown device")),
            "{label}: {body}"
        );
        assert!(
            !body.to_string().contains(&victim),
            "{label}: the revoked id is never named on the wire: {body}"
        );
        assert_revoked_row(&fixture, before);
        assert_no_forwarded_call(&mut victim_socket, "victim").await;
    }

    // Explicit `0`: the inline rollback answers and audits the revoked holder alike.
    env.set(false);
    let before = audit_lines(&fixture).len();
    let (status, body) = send(fixture.app(), aggregate_call(&token, 83, "mcp://files")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_revoked_row(&fixture, before);
    assert_no_forwarded_call(&mut victim_socket, "victim").await;

    // The revoked holder outside the token: same 404 wire answer, and the row names
    // the scope (`device_not_permitted`) instead of the inline `unknown_device`.
    env.set(true);
    let before = audit_lines(&fixture).len();
    let (status, body) = send(fixture.app(), aggregate_call(&token, 84, "mcp://terminal")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"]["code"], json!(-32602), "{body}");
    assert!(
        !body.to_string().contains(&other),
        "the out-of-scope revoked id is never named on the wire: {body}"
    );
    let rows: Vec<Value> = audit_lines(&fixture)[before..].to_vec();
    assert_eq!(rows.len(), 1, "exactly one console row: {rows:?}");
    assert_eq!(rows[0]["kind"], json!("denied"));
    assert_eq!(rows[0]["detail"], json!("device_not_permitted"));
    assert_eq!(rows[0]["device_id"], json!("mcp://terminal"));
    assert_eq!(rows[0]["token_id"], json!(token_id));
    assert_no_forwarded_call(&mut other_socket, "other").await;
    assert_no_forwarded_call(&mut victim_socket, "victim").await;
}

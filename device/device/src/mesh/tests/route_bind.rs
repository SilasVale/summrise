//! The P5-3 route binding and direct-fallback tests.
//!
//! A pure move from `mesh/tests.rs`. The assertions are unchanged; the shared
//! fixtures stay in the parent test module and are reached through [`super`].

use super::*;

#[tokio::test]
async fn a_dead_direct_candidate_falls_back_to_the_relay_and_still_answers() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (mut dialer, target) = ordered(
        device("mesh-relay-a", &broker, Some(relay)),
        device("mesh-relay-b", &broker, Some(relay)),
    );
    dialer.link.punch_timeout_ms = DEAD_PUNCH_TIMEOUT_MS;

    let target_session = target.link.join().await.expect("the target joins the mesh");
    let _serving = tokio::spawn(serve(
        target_session.serve_half(),
        target.server.clone(),
        signing().verifying_key(),
        target.peer_id(),
        target.link.route,
    ));

    // The target still answers on its bound address, but the candidate it publishes is a UDP
    // socket that reads nothing: the dialer's QUIC handshake can never complete, so the punch
    // must time out and the path must fall to the relay floor.
    let dead = UdpSocket::bind("127.0.0.1:0")
        .await
        .expect("a dead UDP port");
    Rendezvous::new(
        target.link.identity.clone(),
        vec![Candidate::new(
            CandidateKind::Udp,
            dead.local_addr().expect("the dead address").to_string(),
            now_ms(),
        )],
        REGISTRATION_TTL_MS,
    )
    .register(&broker)
    .await
    .expect("the dead candidate is registered");

    let mut session = dialer.link.join().await.expect("the dialer joins the mesh");
    let mut channel = timeout(PATIENCE, session.connect(&target.peer_id(), now_ms()))
        .await
        .expect("the connect timed out")
        .expect("the relay channel opens");
    assert!(
        !channel.is_direct(),
        "the dead candidate must force the relay, not a lucky direct handshake"
    );
    assert_eq!(session.path(), PathState::Relayed);

    let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
    let request = Frame {
        kind: Kind::Req,
        id: 11,
        payload: json!({ "id": 106, "mcp": state_call(106), "grant": grant }),
    };
    channel
        .send_frame(&request)
        .await
        .expect("the request goes out over the relay");
    let reply = timeout(PATIENCE, channel.recv_frame())
        .await
        .expect("the relayed answer timed out")
        .expect("the relayed answer arrives");
    assert_eq!(reply.id, 11);
    assert_eq!(reply.payload["id"], 106);
    assert_eq!(
        reply.payload["result"]["id"], 106,
        "the call runs over the relay floor too: {}",
        reply.payload
    );

    let lines = audit_lines(&target.config);
    assert_eq!(lines[0]["decision"], "allow");
    assert_eq!(lines[0]["transport"], "mesh");
}

// ---------------------------------------------------------------------------------------
// P5-3: the callee binds the route inside the one admission pass.
// ---------------------------------------------------------------------------------------

/// Drive the callee's `answer` with an explicit route door, as `handle_channel` builds one.
async fn answer_routed(
    device: &Device,
    device_id: &str,
    caller: &str,
    payload: Value,
    route: Option<(&RouteGrantEnvelope, Option<crate::node::WorkspacePin>)>,
) -> Option<Value> {
    let (route, pin) = match route {
        Some((route, pin)) => (Some(route), pin),
        None => (None, None),
    };
    let value = route.map(|route| serde_json::to_value(route).expect("the route serializes"));
    let door = value.as_ref().map(|value| crate::remote::RouteDoor {
        route: value,
        peer: caller,
        pin,
    });
    answer(
        &device.server,
        &signing().verifying_key(),
        device_id,
        caller,
        &payload,
        door.as_ref(),
        None,
    )
    .await
}

#[tokio::test]
async fn a_valid_route_and_grant_yield_exactly_one_authorize_and_one_audit_pair() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (dialer_device, mut target) = ordered(
        device("mesh-route-valid-a", &broker, Some(relay)),
        device("mesh-route-valid-b", &broker, Some(relay)),
    );
    target.link.route = true;
    let _target_serving = start_serving(&target).await;

    let mut dialer = dialer(&dialer_device, true);
    dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    // The highest epoch: other tests move the process-wide pin and this fixture must never be
    // stale because of them. The floor itself is tested with an explicit pin.
    let route = route_with_epoch(&dialer_device.peer_id(), &target.peer_id(), u64::MAX);
    let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
    crate::mcp::reset_authorize_calls();
    let dialed = timeout(
        PATIENCE,
        dialer.dial(
            &route,
            &signing().verifying_key(),
            state_call(301),
            Some(grant),
            "call-301",
        ),
    )
    .await
    .expect("the dial timed out")
    .expect("a valid route and grant reach the target");
    assert_eq!(dialed.answer["result"]["id"], 301, "{}", dialed.answer);

    assert_eq!(
        crate::mcp::authorize_calls(),
        1,
        "one authorize for one call"
    );
    let lines = audit_lines(&target.config);
    assert_eq!(lines.len(), 2, "one begin and one end: {lines:?}");
    assert_eq!(lines[0]["event"], "begin");
    assert_eq!(lines[0]["decision"], "allow");
    assert_eq!(lines[0]["transport"], "mesh");
    assert_eq!(lines[1]["event"], "end");
    assert_eq!(lines[1]["ok"], true);
}

#[tokio::test]
async fn a_stale_epoch_refusal_writes_one_row_and_no_tool_run() {
    let device = device("mesh-route-stale", "http://127.0.0.1:1", None);
    let device_id = "ab".repeat(32);
    let caller = "cd".repeat(32);
    let route = route_with_epoch(&caller, &device_id, 1);
    let grant = grant_for(&device_id, &["state.get"], now_ms() + 60_000);
    let payload = json!({
        "id": 7,
        "mcp": state_call(302),
        "grant": grant,
        "route": serde_json::to_value(&route).expect("the route serializes"),
    });
    let pin = crate::node::WorkspacePin::from_credential(&"ab".repeat(16), 3);

    crate::mcp::reset_authorize_calls();
    let reply = answer_routed(
        &device,
        &device_id,
        &caller,
        payload,
        Some((&route, Some(pin))),
    )
    .await
    .expect("a refused call is still answered");
    assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
    assert_eq!(
        crate::mcp::authorize_calls(),
        0,
        "the route refusal is before any authorization"
    );
    let lines = audit_lines(&device.config);
    assert_eq!(lines.len(), 2, "one refusal pair: {lines:?}");
    assert_eq!(lines[0]["event"], "begin");
    assert_eq!(lines[0]["decision"], "deny");
    assert_eq!(lines[1]["event"], "end");
    assert_eq!(lines[1]["error_kind"], "stale_epoch");
    assert!(
        lines.iter().all(|line| line["decision"] != "allow"),
        "no tool run was authorized"
    );
}

#[tokio::test]
async fn a_terminal_follow_over_mesh_still_authorizes_one_terminal_read() {
    // The mesh door answers MCP calls only: a follow's `subscribe` is the console channel's,
    // so the read the follow performs is the `terminal.read` this frame carries.
    let device = device("mesh-route-terminal", "http://127.0.0.1:1", None);
    let device_id = "ab".repeat(32);
    let caller = "cd".repeat(32);
    let route = route_with_epoch(&caller, &device_id, 1);
    let grant = grant_for(&device_id, &["terminal.read"], now_ms() + 60_000);
    let read = json!({
        "jsonrpc": "2.0",
        "id": 303,
        "method": "tools/call",
        "params": { "name": "terminal.read", "arguments": { "id": "not-a-session" } },
    });
    let payload = json!({
        "id": 7,
        "mcp": read,
        "grant": grant,
        "route": serde_json::to_value(&route).expect("the route serializes"),
    });

    crate::mcp::reset_authorize_calls();
    let reply = answer_routed(&device, &device_id, &caller, payload, Some((&route, None)))
        .await
        .expect("the read is answered");
    assert_eq!(
        crate::mcp::authorize_calls(),
        1,
        "one terminal read, one authorize"
    );
    let lines = audit_lines(&device.config);
    assert_eq!(lines.len(), 2, "one pair: {lines:?}");
    assert_eq!(lines[0]["tool"], "terminal.read");
    assert_eq!(lines[1]["event"], "end");
    // The read cleared the one authorization; the refusal that follows is the transaction
    // gate (the mesh call rode no session), never a second authorization.
    assert_eq!(lines[1]["error_kind"], "session_required", "{reply}");
}

#[tokio::test]
async fn the_route_member_is_ignored_when_the_flag_is_off() {
    // With the flag off `handle_channel` passes no route door, so a frame that carries one is
    // admitted exactly as a legacy frame: here the grant is the authority.
    let device = device("mesh-route-off", "http://127.0.0.1:1", None);
    let device_id = "ab".repeat(32);
    let caller = "cd".repeat(32);
    // A route for another caller would be refused if it were read.
    let route = route_with_epoch(&"ef".repeat(32), &device_id, 1);
    let grant = grant_for(&device_id, &["state.get"], now_ms() + 60_000);
    let payload = json!({
        "id": 7,
        "mcp": state_call(304),
        "grant": grant,
        "route": serde_json::to_value(&route).expect("the route serializes"),
    });

    let reply = answer_routed(&device, &device_id, &caller, payload, None)
        .await
        .expect("the call runs");
    assert_eq!(reply["result"]["id"], 304, "{reply}");
    assert_eq!(audit_lines(&device.config).len(), 2);
}

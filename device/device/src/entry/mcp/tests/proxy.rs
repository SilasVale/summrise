//! C5: `POST /mcp` proxy handler goldens: principal-only auth, wrapper shape, closed answers,
//! `Mcp` binding on the forwarded inner request, self/remote forward and no local answers.

use axum::body::Body;
use axum::http::{HeaderMap, Request};
use serde_json::{json, Value};

use super::super::control::{DeviceRef, PrepareRefusal, WireRefusal};
use super::super::proxy;
use super::{principal_header, read_response, request_with_principal, Env};

fn inner_call(name: &str) -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":{"x":1}}})
}

fn wrapper_for(target: &DeviceRef, request: Value) -> Value {
    json!({"device_id": target.wire_id, "request": request})
}

fn header_for(env: &Env, target: &DeviceRef, wrapper: &Value) -> String {
    // The credential is bound to the inner JSON-RPC request the target receives. A malformed
    // wrapper has no request; its header value never reaches verification because the wrapper
    // shape is refused first.
    let request = wrapper.get("request").cloned().unwrap_or(Value::Null);
    let binding = crate::principal::RequestBinding::Mcp(&request);
    principal_header(env, target, &binding)
}

async fn reply(env: &Env, request: Request<Body>) -> (u16, HeaderMap, axum::body::Bytes) {
    read_response(proxy::handle(&env.state, request)).await
}

async fn reply_json(env: &Env, request: Request<Body>) -> (u16, Value) {
    let (status, _, bytes) = reply(env, request).await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// Sign and send one well-formed wrapper; returns `(status, value)`.
///
/// The S1 helper signs with fixed holder/proof nonces, so each independent call in a test gets a
/// fresh entry replay log; the replay test drives the handler directly instead.
async fn send(env: &Env, wrapper: Value) -> (u16, Value) {
    let mut state = env.state.clone();
    state.replay = crate::principal::ReplayLog::new();
    let header = header_for(env, &env.target, &wrapper);
    let (status, _, bytes) = read_response(proxy::handle(
        &state,
        request_with_principal("/mcp", wrapper, &header),
    ))
    .await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn hub_device(env: &Env) -> DeviceRef {
    DeviceRef {
        wire_id: "dd".repeat(32),
        name: Some("Hub".to_owned()),
        peer_id: env.own_peer.clone(),
    }
}

#[tokio::test]
async fn principal_only_auth_missing_bearer_cookie_and_malformed_headers() {
    let env = Env::new();
    let wrapper = wrapper_for(&env.target, inner_call("files.read"));

    // No principal, with a bearer, a cookie and a session bearer: still the bare S1 401.
    let raw = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header("content-type", "application/json")
        .header("authorization", "Bearer srm_not-a-real-token")
        .header("cookie", "summrise_session=abc")
        .body(Body::from(wrapper.to_string()))
        .unwrap();
    let (status, headers, bytes) = reply(&env, raw).await;
    assert_eq!(status, 401);
    assert!(
        headers.get("www-authenticate").is_none(),
        "no challenge on /mcp"
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"unauthorized"})
    );
    assert!(env.control.calls().is_empty());
    assert!(env.dialer.calls().is_empty());
    assert!(env.ingress_rows().is_empty());

    // Duplicate principal headers → 400 malformed.
    let duplicate = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header("content-type", "application/json")
        .header("x-summrise-principal-credential", "{}")
        .header("x-summrise-principal-credential", "{}")
        .body(Body::from(wrapper.to_string()))
        .unwrap();
    let (status, _, bytes) = reply(&env, duplicate).await;
    assert_eq!(status, 400);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"malformed"})
    );

    // Malformed credential JSON → 400 malformed.
    let (status, _, bytes) = reply(
        &env,
        request_with_principal("/mcp", wrapper.clone(), "{not-json"),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"malformed"})
    );

    // Oversized principal header → 400 malformed.
    let huge = format!(
        "{{\"pad\":\"{}\"}}",
        "x".repeat(summrise_protocol::MAX_CREDENTIAL_BYTES + 8)
    );
    let (status, _, bytes) = reply(&env, request_with_principal("/mcp", wrapper, &huge)).await;
    assert_eq!(status, 400);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"malformed"})
    );
    assert!(env.control.calls().is_empty());
    assert!(env.dialer.calls().is_empty());
}

#[tokio::test]
async fn wrapper_shape_errors_are_closed_400_or_unsupported_authority() {
    let env = Env::new();
    let target = &env.target;
    let valid_inner = inner_call("files.read");

    let cases: Vec<(&str, Value)> = vec![
        ("missing device_id", json!({"request": valid_inner})),
        (
            "empty device_id",
            json!({"device_id": "", "request": valid_inner}),
        ),
        (
            "device_id wrong type",
            json!({"device_id": 7, "request": valid_inner}),
        ),
        ("missing request", json!({"device_id": target.wire_id})),
        (
            "request not object",
            json!({"device_id": target.wire_id, "request": "x"}),
        ),
        (
            "request missing id",
            json!({"device_id": target.wire_id, "request": {"jsonrpc":"2.0","method":"tools/call","params":{"name":"files.read"}}}),
        ),
        (
            "request id null",
            json!({"device_id": target.wire_id, "request": {"jsonrpc":"2.0","id":null,"method":"tools/call","params":{"name":"files.read"}}}),
        ),
        (
            "request missing params.name",
            json!({"device_id": target.wire_id, "request": {"jsonrpc":"2.0","id":1,"method":"tools/call","params":{}}}),
        ),
        (
            "request empty params.name",
            json!({"device_id": target.wire_id, "request": {"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":""}}}),
        ),
        (
            "request invalid service name",
            json!({"device_id": target.wire_id, "request": {"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"a/b"}}}),
        ),
    ];
    for (label, wrapper) in cases {
        let header = header_for(&env, target, &wrapper);
        let (status, body) =
            reply_json(&env, request_with_principal("/mcp", wrapper, &header)).await;
        assert_eq!(status, 400, "{label}: body {body}");
        assert_eq!(body, json!({"error":"malformed"}), "{label}");
    }

    // Malformed JSON and non-object bodies.
    for raw in ["{bad", "[1,2]", "\"text\"", "null"] {
        let request = Request::builder()
            .method("POST")
            .uri("/mcp")
            .header("content-type", "application/json")
            .header("x-summrise-principal-credential", "{}")
            .body(Body::from(raw))
            .unwrap();
        let (status, body) = reply_json(&env, request).await;
        assert_eq!(status, 400, "raw {raw}");
        assert_eq!(body, json!({"error":"malformed"}), "raw {raw}");
    }

    // A legacy grant member — even null — is refused before anything else.
    for wrapper in [
        json!({"device_id": target.wire_id, "request": valid_inner, "grant": {"whatever": true}}),
        json!({"device_id": target.wire_id, "request": valid_inner, "grant": null}),
        json!({"grant": {"whatever": true}}),
    ] {
        let header = header_for(&env, target, &wrapper);
        let (status, body) =
            reply_json(&env, request_with_principal("/mcp", wrapper, &header)).await;
        assert_eq!(status, 400);
        assert_eq!(body, json!({"error":"unsupported_authority"}));
    }
    assert!(env.control.calls().is_empty());
    assert!(env.dialer.calls().is_empty());
    assert!(env.ingress_rows().is_empty());
}

#[tokio::test]
async fn unknown_foreign_and_policy_denied_devices_are_closed_403_unknown() {
    for refusal in [WireRefusal::Unknown, WireRefusal::PolicyDenied] {
        let env = Env::new();
        env.control
            .wire_devices
            .lock()
            .unwrap()
            .insert(env.target.wire_id.clone(), Err(refusal));
        let wrapper = wrapper_for(&env.target, inner_call("files.read"));
        let header = header_for(&env, &env.target, &wrapper);
        let (status, _, bytes) =
            reply(&env, request_with_principal("/mcp", wrapper, &header)).await;
        assert_eq!(status, 403);
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap(),
            json!({"error":"unknown"})
        );
        assert!(env.dialer.calls().is_empty());
        assert!(env.ingress_rows().is_empty());
        assert!(env.mcp_rows().is_empty());
    }
}

#[tokio::test]
async fn valid_principal_forwards_the_inner_request_with_one_mcp_proxy_row() {
    let env = Env::new();
    let inner = inner_call("files.write");
    let wrapper = wrapper_for(&env.target, inner.clone());
    let (status, body) = send(&env, wrapper.clone()).await;
    assert_eq!(status, 200, "body {body}");
    assert_eq!(body["result"]["content"][0]["text"], "ok");
    let calls = env.dialer.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].caller, "principal");
    assert_eq!(calls[0].target, env.target.peer_id);
    assert_eq!(
        calls[0].mcp, inner,
        "the inner request is forwarded as given, not the wrapper"
    );
    let header = header_for(&env, &env.target, &wrapper);
    let presented: summrise_protocol::PrincipalCredential = serde_json::from_str(&header).unwrap();
    assert_eq!(calls[0].principal.as_ref(), Some(&presented));
    assert!(env
        .control
        .calls()
        .iter()
        .any(|call| call == "issue_route_for_browser"));
    assert!(!env.control.calls().iter().any(|call| call == "prepare"));
    let ingress = env.ingress_rows();
    assert_eq!(ingress.len(), 1);
    assert_eq!(ingress[0]["route"], "mcp.proxy");
    assert_eq!(ingress[0]["target"], env.target.peer_id);
    assert_eq!(ingress[0]["trace"], calls[0].trace);
    assert_eq!(ingress[0]["status"], 200);
    let rows = env.mcp_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["caller"], "console");
    assert_eq!(rows[0]["device_id"], env.target.wire_id);
    assert_eq!(rows[0]["tool"], "files.write");
    assert_eq!(rows[0]["trace"], calls[0].trace);
    assert!(rows[0].get("token_id").is_none());
}

#[tokio::test]
async fn poll_is_accepted_and_ignored_and_a_bearer_beside_the_principal_is_not_an_authority() {
    let env = Env::new();
    let wrapper = json!({
        "device_id": env.target.wire_id,
        "request": inner_call("files.read"),
        "poll": true,
    });
    let header = header_for(&env, &env.target, &wrapper);
    let request = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header("content-type", "application/json")
        .header("authorization", "Bearer srm_not-a-real-token")
        .header("cookie", "summrise_session=abc")
        .header("x-summrise-principal-credential", &header)
        .body(Body::from(wrapper.to_string()))
        .unwrap();
    let (status, headers, bytes) = reply(&env, request).await;
    assert_eq!(status, 200, "body {}", String::from_utf8_lossy(&bytes));
    assert!(headers.get("www-authenticate").is_none());
    assert_eq!(env.dialer.calls().len(), 1);
    assert_eq!(
        env.ingress_rows().len(),
        1,
        "poll still writes one mcp.proxy row"
    );
    assert_eq!(env.mcp_rows().len(), 1);
    assert_eq!(env.mcp_rows()[0]["caller"], "console");
}

#[tokio::test]
async fn no_local_answers_initialize_ping_unknown_method_and_target_error_pass_through() {
    let env = Env::new();
    env.dialer.set_reply(Ok(json!({
        "jsonrpc":"2.0","id":1,"result":{"capabilities":{},"serverInfo":{"name":"target","version":"1"}}
    })));
    let initialize =
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"name":"files.read"}});
    let (status, body) = send(&env, wrapper_for(&env.target, initialize.clone())).await;
    assert_eq!(status, 200);
    assert_eq!(
        body["result"]["serverInfo"]["name"], "target",
        "initialize comes from the target"
    );
    assert_eq!(env.dialer.calls()[0].mcp, initialize);

    env.dialer
        .set_reply(Ok(json!({"jsonrpc":"2.0","id":2,"result":{}})));
    let ping = json!({"jsonrpc":"2.0","id":2,"method":"ping","params":{"name":"files.read"}});
    let (status, body) = send(&env, wrapper_for(&env.target, ping.clone())).await;
    assert_eq!(status, 200);
    assert_eq!(body, json!({"jsonrpc":"2.0","id":2,"result":{}}));
    assert_eq!(env.dialer.calls()[1].mcp, ping);

    env.dialer.set_reply(Ok(
        json!({"jsonrpc":"2.0","id":3,"error":{"code":-32601,"message":"method not found"}}),
    ));
    let unknown =
        json!({"jsonrpc":"2.0","id":3,"method":"resources/list","params":{"name":"files.read"}});
    let (status, body) = send(&env, wrapper_for(&env.target, unknown)).await;
    assert_eq!(status, 200);
    assert_eq!(
        body["error"]["code"], -32601,
        "unknown method comes from the target"
    );
    assert_eq!(env.dialer.calls().len(), 3);
    assert_eq!(env.ingress_rows().len(), 3);
    assert_eq!(env.mcp_rows().len(), 3);
    for row in env.mcp_rows() {
        assert_eq!(row["caller"], "console");
        assert_eq!(row["device_id"], env.target.wire_id);
    }
}

#[tokio::test]
async fn target_error_passes_through_and_a_dial_failure_is_502_unreachable_with_one_row() {
    let env = Env::new();
    env.dialer.set_reply(Ok(
        json!({"jsonrpc":"2.0","id":1,"error":{"code":-32603,"message":"target said no"}}),
    ));
    let (status, body) = send(&env, wrapper_for(&env.target, inner_call("files.read"))).await;
    assert_eq!(status, 200);
    assert_eq!(body["error"]["code"], -32603);
    assert_eq!(env.ingress_rows().len(), 1);
    assert_eq!(env.mcp_rows().len(), 1);

    let env = Env::new();
    env.dialer.set_reply(Err(()));
    let (status, body) = send(&env, wrapper_for(&env.target, inner_call("files.read"))).await;
    assert_eq!(status, 502);
    assert_eq!(body, json!({"error":"unreachable"}));
    let ingress = env.ingress_rows();
    assert_eq!(ingress.len(), 1);
    assert_eq!(ingress[0]["route"], "mcp.proxy");
    assert_eq!(ingress[0]["status"], 502);
    assert_eq!(ingress[0]["bytes"], 0);
    assert_eq!(env.mcp_rows().len(), 1);
}

#[tokio::test]
async fn a_malformed_target_answer_is_502_bad_gateway_and_a_route_refusal_is_pre_dial() {
    let env = Env::new();
    env.dialer.set_raw_payload(json!({"unexpected": true}));
    let (status, body) = send(&env, wrapper_for(&env.target, inner_call("files.read"))).await;
    assert_eq!(status, 502);
    assert_eq!(body, json!({"error":"bad_gateway"}));
    assert_eq!(env.ingress_rows().len(), 1);
    assert_eq!(env.ingress_rows()[0]["status"], 502);
    assert_eq!(env.mcp_rows().len(), 1);

    for refusal in [PrepareRefusal::Unavailable, PrepareRefusal::BadFacts] {
        let env = Env::new();
        env.control
            .issue_override
            .lock()
            .unwrap()
            .replace(Err(refusal));
        let (status, headers, bytes) = {
            let wrapper = wrapper_for(&env.target, inner_call("files.read"));
            let header = header_for(&env, &env.target, &wrapper);
            reply(&env, request_with_principal("/mcp", wrapper, &header)).await
        };
        if refusal == PrepareRefusal::Unavailable {
            // A closed 503 names the cause, says nothing ran and carries retry advice (O10);
            // the aggregate doors additionally reshape it into an HTTP 200 MCP error.
            assert_eq!(status, 503);
            assert_eq!(
                serde_json::from_slice::<Value>(&bytes).unwrap(),
                json!({
                    "error":"unavailable",
                    "message":"the gateway has no route to that machine right now (it may be offline or restarting); no tool ran, retry once it is reachable",
                    "retry_after_ms": 1000,
                })
            );
            assert_eq!(headers.get("retry-after").unwrap(), "1");
        } else {
            assert_eq!(status, 502);
            assert_eq!(
                serde_json::from_slice::<Value>(&bytes).unwrap(),
                json!({"error":"bad_gateway"})
            );
        }
        assert!(env.dialer.calls().is_empty());
        assert!(env.ingress_rows().is_empty());
        assert!(env.mcp_rows().is_empty());
    }
}

#[tokio::test]
async fn pre_dial_budget_is_413_with_no_row_and_no_dial() {
    let env = Env::new();
    let huge = "x".repeat(summrise_mesh::frame::MAX_FRAME_BYTES + 1024);
    let inner = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"files.read","arguments":{"pad":huge}}});
    let wrapper = wrapper_for(&env.target, inner);
    let header = header_for(&env, &env.target, &wrapper);
    let (status, _, bytes) = reply(&env, request_with_principal("/mcp", wrapper, &header)).await;
    assert_eq!(status, 413);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"payload_too_large"})
    );
    assert!(env.dialer.calls().is_empty());
    assert!(env.ingress_rows().is_empty());
    assert!(env.mcp_rows().is_empty());
}

#[tokio::test]
async fn self_target_executes_the_hub_device_without_route_or_dial() {
    let env = Env::new();
    let hub = hub_device(&env);
    env.control
        .wire_devices
        .lock()
        .unwrap()
        .insert(hub.wire_id.clone(), Ok(hub.clone()));
    let inner = inner_call("files.read");
    let wrapper = wrapper_for(&hub, inner.clone());
    let header = header_for(&env, &hub, &wrapper);
    let (status, body) = reply_json(&env, request_with_principal("/mcp", wrapper, &header)).await;
    assert_eq!(status, 200, "body {body}");
    assert_eq!(body["result"]["content"][0]["text"], "self");
    assert!(env.dialer.calls().is_empty(), "self never dials");
    let calls = env.self_device.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].caller, "principal");
    assert_eq!(calls[0].mcp, inner);
    assert_eq!(env.ingress_rows().len(), 1);
    assert_eq!(env.ingress_rows()[0]["route"], "mcp.proxy");
    assert_eq!(env.ingress_rows()[0]["target"], env.own_peer);
    assert_eq!(env.ingress_rows()[0]["trace"], calls[0].trace);
    assert_eq!(env.mcp_rows().len(), 1);
    assert_eq!(env.mcp_rows()[0]["caller"], "console");
    assert_eq!(env.mcp_rows()[0]["device_id"], hub.wire_id);
}

#[tokio::test]
async fn workspace_mismatch_bad_proof_and_missing_pin_are_the_closed_refusals() {
    // Claims workspace != pin → 403 unknown.
    let env = Env::new();
    let mut state = env.state.clone();
    state.workspace_pin = Some(("08".repeat(16), 1));
    let wrapper = wrapper_for(&env.target, inner_call("files.read"));
    let header = header_for(&env, &env.target, &wrapper);
    let (status, _, bytes) = read_response(proxy::handle(
        &state,
        request_with_principal("/mcp", wrapper.clone(), &header),
    ))
    .await;
    assert_eq!(status, 403);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"unknown"})
    );

    // Tampered holder proof → 403 unauthorized, no dial/rows.
    let env = Env::new();
    let wrapper = wrapper_for(&env.target, inner_call("files.read"));
    let header = header_for(&env, &env.target, &wrapper);
    let mut value: Value = serde_json::from_str(&header).unwrap();
    let signature = value["proof"]["signature"].as_str().unwrap().to_owned();
    // Flip the last nibble to a different value: replacing it with a fixed `0` was a no-op
    // whenever the generated signature already ended in `0`, letting the "tampered" proof verify.
    let flipped = if signature.ends_with('0') { '1' } else { '0' };
    value["proof"]["signature"] = json!(format!("{}{flipped}", &signature[..signature.len() - 1]));
    let (status, _, bytes) = reply(
        &env,
        request_with_principal("/mcp", wrapper, &value.to_string()),
    )
    .await;
    assert_eq!(status, 403);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"unauthorized"})
    );
    assert!(env.dialer.calls().is_empty());
    assert!(env.ingress_rows().is_empty());

    // No pin → 503 unavailable.
    let env = Env::new();
    let mut state = env.state.clone();
    state.workspace_pin = None;
    let wrapper = wrapper_for(&env.target, inner_call("files.read"));
    let header = header_for(&env, &env.target, &wrapper);
    let (status, _, bytes) = read_response(proxy::handle(
        &state,
        request_with_principal("/mcp", wrapper, &header),
    ))
    .await;
    assert_eq!(status, 503);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"unavailable"})
    );
    assert!(env.dialer.calls().is_empty());
    assert!(env.ingress_rows().is_empty());
}

#[tokio::test]
async fn a_replayed_proof_is_refused_by_the_shared_entry_replay_log() {
    let env = Env::new();
    let wrapper = wrapper_for(&env.target, inner_call("files.read"));
    let header = header_for(&env, &env.target, &wrapper);
    let (status, _) = reply_json(
        &env,
        request_with_principal("/mcp", wrapper.clone(), &header),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(env.dialer.calls().len(), 1);
    let (status, body) = reply_json(&env, request_with_principal("/mcp", wrapper, &header)).await;
    assert_eq!(status, 403);
    assert_eq!(body, json!({"error":"unauthorized"}));
    assert_eq!(
        env.dialer.calls().len(),
        1,
        "the replay is refused before any second dial"
    );
    assert_eq!(env.ingress_rows().len(), 1);
    assert_eq!(env.mcp_rows().len(), 1);
}

#[tokio::test]
async fn hub_gates_and_8_mib_body_cap_precede_control_and_dial() {
    let env = Env::new();
    let mut node = env.state.clone();
    node.role = crate::config::Role::Node;
    let wrapper = wrapper_for(&env.target, inner_call("files.read"));
    let header = header_for(&env, &env.target, &wrapper);
    let (status, _, bytes) = read_response(proxy::handle(
        &node,
        request_with_principal("/mcp", wrapper.clone(), &header),
    ))
    .await;
    assert_eq!(status, 403);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"hub_only"})
    );
    assert!(env.control.calls().is_empty());

    let mut no_control = env.state.clone();
    no_control.control = None;
    let (status, _, bytes) = read_response(proxy::handle(
        &no_control,
        request_with_principal("/mcp", wrapper.clone(), &header),
    ))
    .await;
    assert_eq!(status, 503);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"unavailable"})
    );

    // Over 8 MiB after a valid principal header: 413 payload_too_large, no control/dial/rows.
    let small = wrapper_for(&env.target, inner_call("files.read"));
    let header = header_for(&env, &env.target, &small);
    let huge = "x".repeat(super::super::wire::MAX_BODY_BYTES + 1024);
    let raw = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header("content-type", "application/json")
        .header("x-summrise-principal-credential", &header)
        .body(Body::from(format!(r#"{{"pad":"{huge}"}}"#)))
        .unwrap();
    let (status, _, bytes) = reply(&env, raw).await;
    assert_eq!(status, 413);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"payload_too_large"})
    );
    assert!(env.control.calls().is_empty());
    assert!(env.dialer.calls().is_empty());
    assert!(env.ingress_rows().is_empty());
}

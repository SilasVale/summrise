//! C4: `POST /mcp/:device` handler goldens: token branch, grant branch and S1 principal compat.

use axum::body::Body;
use axum::http::{HeaderMap, Request};
use serde_json::{json, Value};

use super::super::control::{DeviceRef, GrantRefusalCode, TokenFacts, TokenRefusal, WireRefusal};
use super::super::credentials::device_door;
use super::super::standard;
use super::{
    device, device_facts, fleet_facts, hex_encode, principal_header, read_response, request,
    request_with_principal, token_string, with_bearer, Env,
};
use summrise_protocol::{GrantEnvelope, PrincipalCredential};

fn door_of(env: &Env) -> String {
    device_door(&env.target.wire_id)
}

fn path_of(env: &Env) -> String {
    format!("/mcp/{}", env.target.wire_id)
}

async fn reply(
    env: &Env,
    device_id: &str,
    request: Request<Body>,
) -> (u16, HeaderMap, axum::body::Bytes) {
    read_response(standard::handle(&env.state, device_id, request)).await
}

async fn reply_json(env: &Env, device_id: &str, request: Request<Body>) -> (u16, Value) {
    let (status, _, bytes) = reply(env, device_id, request).await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn tool_list(tools: &[&str]) -> Value {
    json!({
        "jsonrpc":"2.0","id":1,
        "result": {"tools": tools.iter().map(|name| json!({"name": name, "description": "d"})).collect::<Vec<_>>()}
    })
}

fn mcp_call(name: &str) -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":{}}})
}

fn raw_mcp() -> Value {
    mcp_call("files.read")
}

/// A device token for `env.target` with the given tools, installed in the fake control.
fn device_token(env: &Env, tag: &str, tools: &[&str]) -> String {
    let token = token_string(tag);
    env.control
        .token(&token, device_facts("tok-dev", &env.target, tools));
    token
}

/// A fleet token, installed in the fake control.
fn fleet_token(env: &Env, tag: &str, tools: &[&str]) -> String {
    let token = token_string(tag);
    env.control.token(
        &token,
        fleet_facts(
            "tok-fleet",
            env.control.scoped.lock().unwrap().clone(),
            tools,
        ),
    );
    token
}

/// The raw hex bearer for a valid presented grant for `env.target`.
fn grant_bearer(env: &Env, facts: &TokenFacts) -> (String, GrantEnvelope) {
    let grant = env.control.grant_for(&env.target, facts, env.now);
    let raw = hex_encode(serde_json::to_vec(&grant).unwrap().as_slice());
    (raw, grant)
}

fn register_grant(
    env: &Env,
    raw: &str,
    result: Result<(GrantEnvelope, Option<summrise_protocol::SubkeyCertificate>), GrantRefusalCode>,
) {
    env.control
        .grants
        .lock()
        .unwrap()
        .insert(raw.to_owned(), result);
}

/// A second device token target, for mismatch tests.
fn other_device() -> DeviceRef {
    device("dd", "ee", Some("Delta"))
}

#[tokio::test]
async fn hub_gate_and_multiple_authorities_refuse_before_any_control_call() {
    let env = Env::new();
    let mut node = env.state.clone();
    node.role = crate::config::Role::Node;
    let (status, _, bytes) = read_response(standard::handle(
        &node,
        &env.target.wire_id,
        with_bearer(request("/mcp/x", Some(raw_mcp())), &token_string("a1")),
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
    let (status, _, bytes) = read_response(standard::handle(
        &no_control,
        &env.target.wire_id,
        request("/mcp/x", Some(raw_mcp())),
    ))
    .await;
    assert_eq!(status, 503);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"unavailable"})
    );

    // Both authorities present: 400 multiple_authorities, no control/body/row.
    let both = with_bearer(
        request_with_principal("/mcp/x", raw_mcp(), "not-even-json"),
        &token_string("a2"),
    );
    let (status, _, bytes) = reply(&env, &env.target.wire_id, both).await;
    assert_eq!(status, 400);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"multiple_authorities"})
    );
    assert!(env.control.calls().is_empty());
    assert!(env.ingress_rows().is_empty());
}

#[tokio::test]
async fn content_negotiation_is_415_406_before_auth_on_the_bearer_paths() {
    let env = Env::new();
    let bare = Request::builder()
        .method("POST")
        .uri(path_of(&env))
        .header("authorization", format!("Bearer {}", token_string("a3")))
        .body(Body::from("{}"))
        .unwrap();
    let (status, _, bytes) = reply(&env, &env.target.wire_id, bare).await;
    assert_eq!(status, 415);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"unsupported_media_type"})
    );

    let sse = Request::builder()
        .method("POST")
        .uri(path_of(&env))
        .header("content-type", "application/json")
        .header("accept", "text/event-stream")
        .header("authorization", format!("Bearer {}", token_string("a3")))
        .body(Body::from("{}"))
        .unwrap();
    let (status, _, bytes) = reply(&env, &env.target.wire_id, sse).await;
    assert_eq!(status, 406);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"not_acceptable"})
    );
    assert!(env.control.calls().is_empty());
}

#[tokio::test]
async fn shape_401_family_names_the_device_door_and_touches_no_control() {
    let env = Env::new();
    let door = door_of(&env);
    let cases = [
        (
            request(&path_of(&env), Some(raw_mcp())),
            "Bearer realm=\"summrise-console\"",
            format!("this is the MCP door at {door}; the request carried no bearer token. Send the device token (srm_…) as \"Authorization: Bearer …\""),
        ),
        (
            {
                let mut req = request(&path_of(&env), Some(raw_mcp()));
                req.headers_mut().insert("authorization", "Basic abc".parse().unwrap());
                req
            },
            "Bearer realm=\"summrise-console\"",
            format!("this is the MCP door at {door}; the Authorization header is not a Bearer token. Send the device token (srm_…) as \"Authorization: Bearer …\""),
        ),
        (
            with_bearer(request(&path_of(&env), Some(raw_mcp())), "not-a-credential"),
            "Bearer realm=\"summrise-console\", error=\"invalid_token\"",
            format!("this is the MCP door at {door}; the bearer value is neither a grant nor a token this console issued. Send the device token (srm_…) as \"Authorization: Bearer …\""),
        ),
    ];
    for (request, challenge, message) in cases {
        let (status, headers, bytes) = reply(&env, &env.target.wire_id, request).await;
        assert_eq!(status, 401);
        assert_eq!(headers.get("www-authenticate").unwrap(), challenge);
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap(),
            json!({"error":"unauthorized","message": message})
        );
    }
    assert!(env.control.calls().is_empty());
    assert!(env.control.denied().is_empty());
    assert!(env.ingress_rows().is_empty());
}

#[tokio::test]
async fn device_token_refusals_t1_t4_match_the_device_door_sentences() {
    let env = Env::new();
    let door = door_of(&env);
    for (tag, refusal, detail, reason) in [
        ("b1", TokenRefusal::Unknown, "unknown_api_token",
         format!("the bearer token is not one this console issued, or it was revoked; mint a new token for {door}")),
        ("b2", TokenRefusal::Expired, "expired_api_token",
         format!("the bearer token has expired; mint a new one for {door}")),
        ("b3", TokenRefusal::StaleEpoch, "stale_epoch",
         format!("the bearer token is stale: the workspace's grants were rotated after it was minted; mint a new one for {door}")),
        ("b4", TokenRefusal::Member, "member_api_token",
         format!("this token's role is read-only; mint a token with the operator role for {door}")),
    ] {
        let env = Env::new();
        let token = token_string(tag);
        env.control.token_refused(&token, refusal);
        let (status, headers, bytes) = reply(
            &env,
            &env.target.wire_id,
            with_bearer(request(&path_of(&env), Some(raw_mcp())), &token),
        )
        .await;
        assert_eq!(status, 401);
        assert_eq!(
            headers.get("www-authenticate").unwrap(),
            "Bearer realm=\"summrise-console\", error=\"invalid_token\""
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap(),
            json!({"error":"unauthorized","message": format!("this is the MCP door at {door}; {reason}")})
        );
        assert_eq!(env.control.denied(), vec![(None, detail.to_owned())]);
        assert!(env.control.used().is_empty());
        assert!(env.ingress_rows().is_empty());
    }
}

#[tokio::test]
async fn fleet_token_on_a_device_door_is_wrong_endpoint_401() {
    let env = Env::new();
    let door = door_of(&env);
    let token = fleet_token(&env, "c1", &["files.read"]);
    let (status, headers, bytes) = reply(
        &env,
        &env.target.wire_id,
        with_bearer(request(&path_of(&env), Some(raw_mcp())), &token),
    )
    .await;
    assert_eq!(status, 401);
    assert_eq!(
        headers.get("www-authenticate").unwrap(),
        "Bearer realm=\"summrise-console\", error=\"invalid_token\""
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({
            "error":"unauthorized",
            "message": format!("this is the MCP door at {door}; this token is for /mcp/all; a device endpoint takes a device token for that machine")
        })
    );
    assert_eq!(
        env.control.denied(),
        vec![(
            Some("tok-fleet".to_owned()),
            "api_token_wrong_endpoint".to_owned()
        )]
    );
    assert!(env.control.used().is_empty());
    assert!(env.ingress_rows().is_empty());
}

#[tokio::test]
async fn a_device_token_for_another_machine_is_401_mismatch_naming_its_own_door() {
    let env = Env::new();
    let other = other_device();
    let door = door_of(&env);
    let other_door = device_door(&other.wire_id);
    let token = token_string("d1");
    env.control
        .token(&token, device_facts("tok-other", &other, &["files.read"]));
    let (status, headers, bytes) = reply(
        &env,
        &env.target.wire_id,
        with_bearer(request(&path_of(&env), Some(raw_mcp())), &token),
    )
    .await;
    assert_eq!(status, 401);
    assert_eq!(
        headers.get("www-authenticate").unwrap(),
        "Bearer realm=\"summrise-console\", error=\"invalid_token\""
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({
            "error":"unauthorized",
            "message": format!("this is the MCP door at {door}; this token is for {other_door}; it is not accepted at another machine's endpoint")
        })
    );
    assert_eq!(
        env.control.denied(),
        vec![(
            Some("tok-other".to_owned()),
            "api_token_device_mismatch".to_owned()
        )]
    );
    assert!(env.control.used().is_empty());
    assert!(env.ingress_rows().is_empty());
}

#[tokio::test]
async fn token_unknown_device_is_404_and_policy_is_403_after_a_recorded_use() {
    let env = Env::new();
    let token = device_token(&env, "e1", &["files.read"]);
    env.control
        .wire_devices
        .lock()
        .unwrap()
        .insert(env.target.wire_id.clone(), Err(WireRefusal::Unknown));
    let (status, _, bytes) = reply(
        &env,
        &env.target.wire_id,
        with_bearer(request(&path_of(&env), Some(raw_mcp())), &token),
    )
    .await;
    assert_eq!(status, 404);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({
            "error":"unknown_device",
            "message": "there is no machine bbbbbbbbbbbb… in this console's fleet; check the id on the Machines page"
        })
    );
    assert_eq!(env.control.used(), vec!["tok-dev".to_owned()]);
    assert_eq!(
        env.control.denied(),
        vec![(Some("tok-dev".to_owned()), "unknown_device".to_owned())]
    );

    let env = Env::new();
    let token = device_token(&env, "e2", &["files.read"]);
    env.control
        .wire_devices
        .lock()
        .unwrap()
        .insert(env.target.wire_id.clone(), Err(WireRefusal::PolicyDenied));
    let (status, _, bytes) = reply(
        &env,
        &env.target.wire_id,
        with_bearer(request(&path_of(&env), Some(raw_mcp())), &token),
    )
    .await;
    assert_eq!(status, 403);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"workspace_policy_denied"})
    );
    assert_eq!(
        env.control.denied(),
        vec![(
            Some("tok-dev".to_owned()),
            "workspace_policy_denied".to_owned()
        )]
    );
    assert!(env.dialer.calls().is_empty());
    assert!(env.ingress_rows().is_empty());
}

#[tokio::test]
async fn token_local_answers_are_the_entry_initialize_ping_notification_and_method_not_found() {
    let env = Env::new();
    let token = device_token(&env, "f1", &["files.read"]);
    let path = path_of(&env);

    let (status, body) = reply_json(
        &env,
        &env.target.wire_id,
        with_bearer(
            request(
                &path,
                Some(json!({"jsonrpc":"2.0","id":42,"method":"initialize","params":{}})),
            ),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["result"]["serverInfo"]["name"], "summrise-entry");
    assert_eq!(body["result"]["serverInfo"]["version"], "9.9.9");
    assert!(body["result"]["instructions"]
        .as_str()
        .unwrap()
        .contains(&env.target.wire_id));

    let (status, body) = reply_json(
        &env,
        &env.target.wire_id,
        with_bearer(
            request(
                &path,
                Some(json!({"jsonrpc":"2.0","id":"p","method":"ping"})),
            ),
            &token,
        ),
    )
    .await;
    assert_eq!(
        (status, body),
        (200, json!({"jsonrpc":"2.0","id":"p","result":{}}))
    );

    let (status, _, bytes) = reply(
        &env,
        &env.target.wire_id,
        with_bearer(
            request(&path, Some(json!({"jsonrpc":"2.0","method":"ping"}))),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 202);
    assert!(bytes.is_empty());

    let (status, body) = reply_json(
        &env,
        &env.target.wire_id,
        with_bearer(
            request(
                &path,
                Some(json!({"jsonrpc":"2.0","id":3,"method":"resources/list"})),
            ),
            &token,
        ),
    )
    .await;
    assert_eq!(
        (status, body),
        (
            200,
            json!({"jsonrpc":"2.0","id":3,"error":{"code":-32601,"message":"method not found"}})
        )
    );

    let raw = Request::builder()
        .method("POST")
        .uri(&path)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from("{bad"))
        .unwrap();
    let (status, body) = reply_json(&env, &env.target.wire_id, raw).await;
    assert_eq!(status, 400);
    assert_eq!(
        body,
        json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"parse error"}})
    );
    assert!(env.dialer.calls().is_empty());
    assert!(env.ingress_rows().is_empty());
    assert!(env.mcp_rows().is_empty());
}

#[tokio::test]
async fn token_tools_list_forwards_filters_by_tools_and_workspace_without_device_or_aliases() {
    let env = Env::new();
    env.dialer.set_reply(Ok(tool_list(&[
        "files.read",
        "files.write",
        "runs.exec",
        "txn.begin",
        "other.secret",
    ])));
    let token = device_token(&env, "g1", &["files.read", "runs.exec"]);
    let path = path_of(&env);
    let (status, body) = reply_json(
        &env,
        &env.target.wire_id,
        with_bearer(
            request(&path, Some(json!({"jsonrpc":"2.0","id":5,"method":"tools/list","params":{"capability":"runs"}}))),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    let names: Vec<&str> = body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["files.read", "runs.exec", "txn.begin"]);
    for tool in body["result"]["tools"].as_array().unwrap() {
        assert!(
            tool["inputSchema"].get("properties").is_none(),
            "no injected device argument on /mcp/:device"
        );
    }
    let calls = env.dialer.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].target, env.target.peer_id);
    assert_eq!(calls[0].caller, "grant");
    assert_eq!(
        calls[0].mcp["params"]["capability"], "runs",
        "entry-only shaping is not applied on this door"
    );
    assert_eq!(calls[0].mcp["method"], "tools/list");
    let ingress = env.ingress_rows();
    assert_eq!(ingress.len(), 1);
    assert_eq!(ingress[0]["route"], "mcp.device");
    assert_eq!(ingress[0]["target"], env.target.peer_id);
    assert_eq!(ingress[0]["trace"], calls[0].trace);
    assert_eq!(ingress[0]["status"], 200);
    let rows = env.mcp_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["caller"], "client");
    assert_eq!(rows[0]["token_id"], "tok-dev");
    assert_eq!(rows[0]["device_id"], env.target.wire_id);
    assert!(rows[0].get("tool").is_none());
    assert_eq!(rows[0]["trace"], calls[0].trace);
}

#[tokio::test]
async fn token_tools_list_over_1024_tools_is_502_and_target_error_passes_through() {
    let env = Env::new();
    let names: Vec<String> = (0..1025).map(|index| format!("files.t{index}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    env.dialer.set_reply(Ok(tool_list(&refs)));
    let token = device_token(&env, "h1", &["files.read"]);
    let (status, _, bytes) = reply(
        &env,
        &env.target.wire_id,
        with_bearer(
            request(
                &path_of(&env),
                Some(json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}})),
            ),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 502);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"bad_gateway"})
    );
    assert_eq!(env.ingress_rows().len(), 1);
    assert_eq!(env.ingress_rows()[0]["status"], 502);
    assert_eq!(env.mcp_rows().len(), 1);

    let env = Env::new();
    env.dialer.set_reply(Ok(
        json!({"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"method not found"}}),
    ));
    let token = device_token(&env, "h2", &["files.read"]);
    let (status, body) = reply_json(
        &env,
        &env.target.wire_id,
        with_bearer(
            request(
                &path_of(&env),
                Some(json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}})),
            ),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["error"]["code"], -32601);
    assert_eq!(env.ingress_rows().len(), 1);
}

#[tokio::test]
async fn token_tools_call_rewrites_alias_forwards_and_writes_one_pair() {
    let env = Env::new();
    env.dialer.set_reply(Ok(json!({
        "jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"ran"}],"isError":false}
    })));
    let token = device_token(&env, "i1", &["runs.exec"]);
    let (status, body) = reply_json(
        &env,
        &env.target.wire_id,
        with_bearer(
            request(
                &path_of(&env),
                Some(json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"runs_exec","arguments":{"command":"true"}}})),
            ),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["result"]["content"][0]["text"], "ran");
    let calls = env.dialer.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].mcp["params"]["name"], "runs.exec");
    assert_eq!(calls[0].mcp["params"]["arguments"]["command"], "true");
    let ingress = env.ingress_rows();
    assert_eq!(ingress.len(), 1);
    assert_eq!(ingress[0]["route"], "mcp.device");
    assert_eq!(ingress[0]["target"], env.target.peer_id);
    let rows = env.mcp_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["tool"], "runs.exec");
    assert_eq!(rows[0]["token_id"], "tok-dev");
    assert_eq!(rows[0]["caller"], "client");
    assert_eq!(rows[0]["device_id"], env.target.wire_id);

    // Dial failure: 502 unreachable, one ingress row at 502/0.
    let env = Env::new();
    env.dialer.set_reply(Err(()));
    let token = device_token(&env, "i2", &["runs.exec"]);
    let (status, _, bytes) = reply(
        &env,
        &env.target.wire_id,
        with_bearer(request(&path_of(&env), Some(mcp_call("runs.exec"))), &token),
    )
    .await;
    assert_eq!(status, 502);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"unreachable"})
    );
    let ingress = env.ingress_rows();
    assert_eq!(ingress.len(), 1);
    assert_eq!(ingress[0]["status"], 502);
    assert_eq!(ingress[0]["bytes"], 0);
    assert_eq!(env.mcp_rows().len(), 1);
}

#[tokio::test]
async fn token_tools_call_self_executes_without_dial_or_route() {
    let env = Env::new();
    let hub_device = DeviceRef {
        wire_id: "dd".repeat(32),
        name: Some("Hub".to_owned()),
        peer_id: env.own_peer.clone(),
    };
    // The token is for the hub device itself.
    let token = token_string("j1");
    env.control.token(
        &token,
        device_facts("tok-hub", &hub_device, &["files.read"]),
    );
    env.control
        .wire_devices
        .lock()
        .unwrap()
        .insert(hub_device.wire_id.clone(), Ok(hub_device.clone()));
    env.self_device.set_reply(json!({
        "jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"self"}],"isError":false}
    }));
    let (status, body) = reply_json(
        &env,
        &hub_device.wire_id,
        with_bearer(
            request(
                &format!("/mcp/{}", hub_device.wire_id),
                Some(mcp_call("files.read")),
            ),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["result"]["content"][0]["text"], "self");
    assert!(env.dialer.calls().is_empty(), "self never dials");
    let self_calls = env.self_device.calls();
    assert_eq!(self_calls.len(), 1);
    assert_eq!(self_calls[0].caller, "grant");
    let ingress = env.ingress_rows();
    assert_eq!(ingress.len(), 1);
    assert_eq!(ingress[0]["route"], "mcp.device");
    assert_eq!(ingress[0]["target"], env.own_peer);
    assert_eq!(ingress[0]["trace"], self_calls[0].trace);
    let rows = env.mcp_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["device_id"], hub_device.wire_id);
    assert_eq!(rows[0]["trace"], self_calls[0].trace);
}

#[tokio::test]
async fn token_over_budget_is_413_with_no_row_and_no_dial() {
    let env = Env::new();
    let token = device_token(&env, "k1", &["files.read"]);
    let huge = "x".repeat(1024 * 1024 + 1024);
    let (status, _, bytes) = reply(
        &env,
        &env.target.wire_id,
        with_bearer(
            request(
                &path_of(&env),
                Some(json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"files.read","arguments":{"pad":huge}}})),
            ),
            &token,
        ),
    )
    .await;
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
async fn grant_bearer_refusals_are_403_codes_with_one_sink_denied_row_each() {
    let facts = fleet_facts("unused", vec![], &["files.read"]);
    for code in [
        GrantRefusalCode::InvalidSignature,
        GrantRefusalCode::DeviceMismatch,
        GrantRefusalCode::Expired,
        GrantRefusalCode::StaleEpoch,
        GrantRefusalCode::WorkspaceDenied,
    ] {
        let env = Env::new();
        let (raw, _) = grant_bearer(&env, &facts);
        register_grant(&env, &raw, Err(code));
        let (status, _, bytes) = reply(
            &env,
            &env.target.wire_id,
            with_bearer(request(&path_of(&env), Some(raw_mcp())), &raw),
        )
        .await;
        assert_eq!(status, 403);
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap(),
            json!({"error": code.code()})
        );
        let denied = env.denied_rows();
        assert_eq!(denied.len(), 1, "one S4 denied row per grant refusal");
        assert_eq!(denied[0]["detail"], code.code());
        assert_eq!(denied[0]["status"], 403);
        assert_eq!(denied[0]["caller"], "client");
        assert!(
            env.control.denied().is_empty(),
            "grant-bearer failures go to the sink, not control"
        );
        assert!(env.dialer.calls().is_empty());
        assert!(env.ingress_rows().is_empty());
    }
}

#[tokio::test]
async fn grant_valid_list_forwards_presented_grant_unchanged_without_child_grant() {
    let env = Env::new();
    let facts = fleet_facts("unused", vec![], &["files.read", "runs.exec"]);
    let (raw, grant) = grant_bearer(&env, &facts);
    register_grant(&env, &raw, Ok((grant.clone(), None)));
    env.dialer.set_reply(Ok(tool_list(&[
        "files.read",
        "files.write",
        "runs.exec",
        "txn.begin",
    ])));
    let (status, body) = reply_json(
        &env,
        &env.target.wire_id,
        with_bearer(
            request(
                &path_of(&env),
                Some(json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}})),
            ),
            &raw,
        ),
    )
    .await;
    assert_eq!(status, 200);
    let names: Vec<&str> = body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["files.read", "runs.exec", "txn.begin"]);
    assert!(env
        .control
        .calls()
        .iter()
        .any(|call| call == "verify_grant_bearer"));
    assert!(env
        .control
        .calls()
        .iter()
        .any(|call| call == "issue_route_for_browser"));
    assert!(
        !env.control.calls().iter().any(|call| call == "prepare"),
        "grant bearer gets a route only, never a child grant"
    );
    let calls = env.dialer.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].caller, "grant");
    assert_eq!(
        calls[0].grant.as_ref(),
        Some(&grant),
        "presented grant forwarded unchanged"
    );
    assert_eq!(calls[0].target, env.target.peer_id);
    assert_eq!(calls[0].mcp["method"], "tools/list");
    let ingress = env.ingress_rows();
    assert_eq!(ingress.len(), 1);
    assert_eq!(ingress[0]["route"], "mcp.device");
    assert_eq!(ingress[0]["target"], env.target.peer_id);
    let rows = env.mcp_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["caller"], "client");
    assert!(
        rows[0].get("token_id").is_none(),
        "a grant call has no token id"
    );
    assert_eq!(rows[0]["device_id"], env.target.wire_id);
    assert_eq!(rows[0]["trace"], calls[0].trace);
}

#[tokio::test]
async fn grant_tools_call_forwards_presented_grant_and_self_uses_self_execution() {
    let env = Env::new();
    let facts = fleet_facts("unused", vec![], &["runs.exec"]);
    let (raw, grant) = grant_bearer(&env, &facts);
    register_grant(&env, &raw, Ok((grant.clone(), None)));
    let (status, _) = reply_json(
        &env,
        &env.target.wire_id,
        with_bearer(request(&path_of(&env), Some(mcp_call("runs.exec"))), &raw),
    )
    .await;
    assert_eq!(status, 200);
    let calls = env.dialer.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].grant.as_ref(), Some(&grant));
    assert_eq!(calls[0].mcp["method"], "tools/call");
    assert_eq!(env.mcp_rows()[0]["tool"], "runs.exec");

    // Self: the target is the hub device; no route, no dial, self executor runs.
    let env = Env::new();
    let hub_device = DeviceRef {
        wire_id: "dd".repeat(32),
        name: None,
        peer_id: env.own_peer.clone(),
    };
    let facts = fleet_facts("unused", vec![], &["files.read"]);
    let mut grant = env.control.grant_for(&hub_device, &facts, env.now);
    grant.grant.device_id = env.own_peer.clone();
    let raw = hex_encode(serde_json::to_vec(&grant).unwrap().as_slice());
    register_grant(&env, &raw, Ok((grant.clone(), None)));
    env.control
        .wire_devices
        .lock()
        .unwrap()
        .insert(hub_device.wire_id.clone(), Ok(hub_device.clone()));
    let (status, body) = reply_json(
        &env,
        &hub_device.wire_id,
        with_bearer(
            request(
                &format!("/mcp/{}", hub_device.wire_id),
                Some(mcp_call("files.read")),
            ),
            &raw,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["result"]["content"][0]["text"], "self");
    assert!(env.dialer.calls().is_empty());
    assert_eq!(env.self_device.calls()[0].caller, "grant");
    assert_eq!(env.ingress_rows()[0]["target"], env.own_peer);
}

#[tokio::test]
async fn grant_local_answers_and_unknown_device_policy_paths() {
    let env = Env::new();
    let facts = fleet_facts("unused", vec![], &["files.read"]);
    let (raw, grant) = grant_bearer(&env, &facts);
    register_grant(&env, &raw, Ok((grant, None)));
    let path = path_of(&env);

    let (status, body) = reply_json(
        &env,
        &env.target.wire_id,
        with_bearer(
            request(
                &path,
                Some(json!({"jsonrpc":"2.0","id":8,"method":"initialize","params":{}})),
            ),
            &raw,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["result"]["serverInfo"]["name"], "summrise-entry");

    let (status, body) = reply_json(
        &env,
        &env.target.wire_id,
        with_bearer(
            request(&path, Some(json!({"jsonrpc":"2.0","id":9,"method":"ping"}))),
            &raw,
        ),
    )
    .await;
    assert_eq!(
        (status, body),
        (200, json!({"jsonrpc":"2.0","id":9,"result":{}}))
    );

    let (status, _, bytes) = reply(
        &env,
        &env.target.wire_id,
        with_bearer(
            request(&path, Some(json!({"jsonrpc":"2.0","method":"ping"}))),
            &raw,
        ),
    )
    .await;
    assert_eq!(status, 202);
    assert!(bytes.is_empty());

    let (status, body) = reply_json(
        &env,
        &env.target.wire_id,
        with_bearer(
            request(
                &path,
                Some(json!({"jsonrpc":"2.0","id":4,"method":"resources/list"})),
            ),
            &raw,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["error"]["code"], -32601);
    assert!(env.dialer.calls().is_empty());
    assert!(env.ingress_rows().is_empty());
    assert!(env.mcp_rows().is_empty());

    // Registry unknown after a valid grant: 404 unknown_device, control denial.
    let env = Env::new();
    let (raw, grant) = grant_bearer(&env, &facts);
    register_grant(&env, &raw, Ok((grant, None)));
    env.control
        .wire_devices
        .lock()
        .unwrap()
        .insert(env.target.wire_id.clone(), Err(WireRefusal::Unknown));
    let (status, _, bytes) = reply(
        &env,
        &env.target.wire_id,
        with_bearer(request(&path_of(&env), Some(raw_mcp())), &raw),
    )
    .await;
    assert_eq!(status, 404);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap()["error"],
        "unknown_device"
    );
    assert_eq!(
        env.control.denied(),
        vec![(None, "unknown_device".to_owned())]
    );

    // Registry policy denied: 403 workspace_policy_denied, control denial.
    let env = Env::new();
    let (raw, grant) = grant_bearer(&env, &facts);
    register_grant(&env, &raw, Ok((grant, None)));
    env.control
        .wire_devices
        .lock()
        .unwrap()
        .insert(env.target.wire_id.clone(), Err(WireRefusal::PolicyDenied));
    let (status, _, bytes) = reply(
        &env,
        &env.target.wire_id,
        with_bearer(request(&path_of(&env), Some(raw_mcp())), &raw),
    )
    .await;
    assert_eq!(status, 403);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"workspace_policy_denied"})
    );
    assert_eq!(
        env.control.denied(),
        vec![(None, "workspace_policy_denied".to_owned())]
    );
}

#[tokio::test]
async fn principal_compat_forwards_the_presented_credential_with_one_mcp_device_row() {
    let env = Env::new();
    let mcp = raw_mcp();
    let binding = crate::principal::RequestBinding::Mcp(&mcp);
    let header = principal_header(&env, &env.target, &binding);
    let path = path_of(&env);
    let (status, body) = reply_json(
        &env,
        &env.target.wire_id,
        request_with_principal(&path, mcp.clone(), &header),
    )
    .await;
    assert_eq!(status, 200, "target body at 200: {body}");
    assert_eq!(body["result"]["content"][0]["text"], "ok");
    let calls = env.dialer.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].caller, "principal");
    assert_eq!(calls[0].target, env.target.peer_id);
    let presented: &PrincipalCredential = calls[0].principal.as_ref().expect("principal forwarded");
    let parsed: PrincipalCredential = serde_json::from_str(&header).expect("header JSON");
    assert_eq!(presented, &parsed, "credential forwarded unchanged");
    let ingress = env.ingress_rows();
    assert_eq!(ingress.len(), 1);
    assert_eq!(ingress[0]["route"], "mcp.device");
    assert_eq!(ingress[0]["target"], env.target.peer_id);
    assert_eq!(ingress[0]["trace"], calls[0].trace);
    let rows = env.mcp_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["caller"], "console");
    assert_eq!(rows[0]["device_id"], env.target.wire_id);
    assert!(rows[0].get("token_id").is_none());
    assert_eq!(rows[0]["trace"], calls[0].trace);
    assert!(
        env.control.calls().iter().all(|call| call != "prepare"),
        "no child grant on the principal path"
    );
}

#[tokio::test]
async fn principal_compat_keeps_s1_refusals_and_never_answers_locally() {
    let env = Env::new();
    let path = path_of(&env);

    // Malformed principal header → 400 malformed, before control/body.
    let (status, _, bytes) = reply(
        &env,
        &env.target.wire_id,
        request_with_principal(&path, raw_mcp(), "{not json"),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"malformed"})
    );
    assert!(env.control.calls().is_empty());

    // Missing call_id → 400 malformed.
    let no_id = json!({"jsonrpc":"2.0","method":"tools/call","params":{"name":"files.read","arguments":{}}});
    let binding = crate::principal::RequestBinding::Mcp(&no_id);
    let header = principal_header(&env, &env.target, &binding);
    let (status, _, bytes) = reply(
        &env,
        &env.target.wire_id,
        request_with_principal(&path, no_id, &header),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"malformed"})
    );

    // Missing requested_service → 400 malformed.
    let no_service = json!({"jsonrpc":"2.0","id":1,"method":"ping","params":{}});
    let binding = crate::principal::RequestBinding::Mcp(&no_service);
    let header = principal_header(&env, &env.target, &binding);
    let (status, _, bytes) = reply(
        &env,
        &env.target.wire_id,
        request_with_principal(&path, no_service, &header),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"malformed"})
    );

    // Unknown/foreign path device → 403 unknown, closed.
    let env = Env::new();
    env.control
        .wire_devices
        .lock()
        .unwrap()
        .insert(env.target.wire_id.clone(), Err(WireRefusal::Unknown));
    let mcp = raw_mcp();
    let binding = crate::principal::RequestBinding::Mcp(&mcp);
    let header = principal_header(&env, &env.target, &binding);
    let (status, _, bytes) = reply(
        &env,
        &env.target.wire_id,
        request_with_principal(&path_of(&env), mcp, &header),
    )
    .await;
    assert_eq!(status, 403);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"unknown"})
    );

    // A valid principal but a workspace pin that names another workspace → 403 unknown.
    let env = Env::new();
    let mut state = env.state.clone();
    state.workspace_pin = Some(("08".repeat(16), 1));
    let mcp = raw_mcp();
    let binding = crate::principal::RequestBinding::Mcp(&mcp);
    let header = principal_header(&env, &env.target, &binding);
    let (status, _, bytes) = read_response(standard::handle(
        &state,
        &env.target.wire_id,
        request_with_principal(&path_of(&env), mcp, &header),
    ))
    .await;
    assert_eq!(status, 403);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"unknown"})
    );

    // Tampered proof → 403 unauthorized.
    let env = Env::new();
    let mcp = raw_mcp();
    let binding = crate::principal::RequestBinding::Mcp(&mcp);
    let header = principal_header(&env, &env.target, &binding);
    let mut value: Value = serde_json::from_str(&header).unwrap();
    let mut signature = value["proof"]["signature"]
        .as_str()
        .unwrap()
        .as_bytes()
        .to_vec();
    signature[0] = if signature[0] == b'0' { b'1' } else { b'0' };
    value["proof"]["signature"] = json!(String::from_utf8(signature).expect("hex is ASCII"));
    let tampered = value.to_string();
    let (status, _, bytes) = reply(
        &env,
        &env.target.wire_id,
        request_with_principal(&path_of(&env), mcp, &tampered),
    )
    .await;
    assert_eq!(status, 403);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"unauthorized"})
    );
    assert!(env.dialer.calls().is_empty());
    assert!(env.ingress_rows().is_empty());
}

#[tokio::test]
async fn principal_compat_has_no_415_406_and_forwards_non_tool_requests() {
    let env = Env::new();
    // A raw `ping`-shaped request with a name passes S1's requested_service check and is forwarded;
    // Accept: text/event-stream and a missing Content-Type do not trigger 406/415.
    let mcp = json!({"jsonrpc":"2.0","id":3,"method":"ping","params":{"name":"files.read"}});
    let binding = crate::principal::RequestBinding::Mcp(&mcp);
    let header = principal_header(&env, &env.target, &binding);
    env.dialer
        .set_reply(Ok(json!({"jsonrpc":"2.0","id":3,"result":{"pong":true}})));
    let request = Request::builder()
        .method("POST")
        .uri(path_of(&env))
        .header("accept", "text/event-stream")
        .header("x-summrise-principal-credential", &header)
        .body(Body::from(mcp.to_string()))
        .unwrap();
    let (status, body) = reply_json(&env, &env.target.wire_id, request).await;
    assert_eq!(status, 200);
    assert_eq!(body, json!({"jsonrpc":"2.0","id":3,"result":{"pong":true}}));
    assert_eq!(
        env.dialer.calls().len(),
        1,
        "no local ping answer on the principal path"
    );
    assert_eq!(env.ingress_rows().len(), 1);
}

#[tokio::test]
async fn principal_compat_self_executes_the_hub_device() {
    let env = Env::new();
    let hub_device = DeviceRef {
        wire_id: "dd".repeat(32),
        name: Some("Hub".to_owned()),
        peer_id: env.own_peer.clone(),
    };
    env.control
        .wire_devices
        .lock()
        .unwrap()
        .insert(hub_device.wire_id.clone(), Ok(hub_device.clone()));
    let mcp = raw_mcp();
    let binding = crate::principal::RequestBinding::Mcp(&mcp);
    let header = principal_header(&env, &hub_device, &binding);
    let (status, body) = reply_json(
        &env,
        &hub_device.wire_id,
        request_with_principal(&format!("/mcp/{}", hub_device.wire_id), mcp, &header),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["result"]["content"][0]["text"], "self");
    assert!(env.dialer.calls().is_empty());
    assert_eq!(env.self_device.calls()[0].caller, "principal");
    let ingress = env.ingress_rows();
    assert_eq!(ingress.len(), 1);
    assert_eq!(ingress[0]["route"], "mcp.device");
    assert_eq!(ingress[0]["target"], env.own_peer);
    assert_eq!(env.mcp_rows()[0]["caller"], "console");
    assert_eq!(env.mcp_rows()[0]["device_id"], hub_device.wire_id);
}

#[tokio::test]
async fn bearer_body_over_8_mib_and_principal_over_8_mib_are_413_after_credential() {
    let env = Env::new();
    let token = device_token(&env, "l1", &["files.read"]);
    let huge = "x".repeat(super::super::wire::MAX_BODY_BYTES + 1024);
    let body = format!(r#"{{"jsonrpc":"2.0","id":1,"method":"ping","pad":"{huge}"}}"#);
    let raw = Request::builder()
        .method("POST")
        .uri(path_of(&env))
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(body))
        .unwrap();
    let (status, _, bytes) = reply(&env, &env.target.wire_id, raw).await;
    assert_eq!(status, 413);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"payload_too_large"})
    );
    assert_eq!(env.control.used(), vec!["tok-dev".to_owned()]);
    assert!(env.ingress_rows().is_empty());

    let env = Env::new();
    let mcp = raw_mcp();
    let binding = crate::principal::RequestBinding::Mcp(&mcp);
    let header = principal_header(&env, &env.target, &binding);
    let huge = "x".repeat(super::super::wire::MAX_BODY_BYTES + 1024);
    let raw = Request::builder()
        .method("POST")
        .uri(path_of(&env))
        .header("x-summrise-principal-credential", &header)
        .body(Body::from(format!(r#"{{"pad":"{huge}"}}"#)))
        .unwrap();
    let (status, _, bytes) = reply(&env, &env.target.wire_id, raw).await;
    assert_eq!(status, 413);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"payload_too_large"})
    );
    assert!(env.ingress_rows().is_empty());
}

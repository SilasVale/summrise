//! C3: `POST /mcp/all` handler goldens and forward behavior.

use axum::body::Body;
use axum::http::{HeaderMap, Request};
use serde_json::{json, Value};

use super::super::aggregate;
use super::super::control::{DeviceRef, PrepareRefusal, Resolution};
use super::super::wire::{MAX_BODY_BYTES, PROTOCOL_VERSION};
use super::{
    device, directory_has, fleet_facts, hex_encode, read_response, request, token_string,
    with_bearer, Env,
};

const DOOR: &str = "/mcp/all";

fn tools_body(tools: &[&str]) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": { "tools": tools.iter().map(|name| json!({"name": name, "description": "d"})).collect::<Vec<_>>() }
    })
}

fn call_body(tools: &[&str]) -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tools.first().copied().unwrap_or("files.read"),"arguments":{}}})
}

async fn reply(env: &Env, request: Request<Body>) -> (u16, HeaderMap, axum::body::Bytes) {
    read_response(aggregate::handle(&env.state, request)).await
}

async fn reply_json(env: &Env, request: Request<Body>) -> (u16, Value) {
    let (status, _, bytes) = reply(env, request).await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// A fleet token over the env's target with the given tools and a valid bearer header.
fn armed(env: &Env, tag: &str, tools: &[&str]) -> String {
    let token = token_string(tag);
    env.control.token(
        &token,
        fleet_facts("tok-1", env.control.scoped.lock().unwrap().clone(), tools),
    );
    token
}

#[tokio::test]
async fn hub_gate_answers_hub_only_and_unavailable_before_anything_else() {
    let env = Env::new();
    let mut node = env.state.clone();
    node.role = crate::config::Role::Node;
    let (status, headers, bytes) = read_response(aggregate::handle(
        &node,
        request(DOOR, Some(json!({"x":1}))),
    ))
    .await;
    assert_eq!(status, 403);
    assert!(headers.get("www-authenticate").is_none());
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"hub_only"})
    );
    assert!(env.control.calls().is_empty());
    assert!(env.ingress_rows().is_empty());

    let mut no_control = env.state.clone();
    no_control.control = None;
    let (status, _, bytes) = read_response(aggregate::handle(
        &no_control,
        request(DOOR, Some(json!({"x":1}))),
    ))
    .await;
    assert_eq!(status, 503);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"unavailable"})
    );
    assert!(env.control.calls().is_empty());
    assert!(env.ingress_rows().is_empty());
}

#[tokio::test]
async fn content_type_and_accept_are_refused_before_auth_with_no_control_call() {
    let env = Env::new();
    let bare = Request::builder()
        .method("POST")
        .uri(DOOR)
        .body(Body::from("{}"))
        .unwrap();
    // No content-type → 415.
    let (status, _, bytes) = read_response(aggregate::handle(&env.state, bare)).await;
    assert_eq!(status, 415);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"unsupported_media_type"})
    );

    // JSON content-type, Accept only SSE → 406.
    let sse = Request::builder()
        .method("POST")
        .uri(DOOR)
        .header("content-type", "application/json")
        .header("accept", "text/event-stream")
        .header("authorization", format!("Bearer {}", token_string("a1")))
        .body(Body::from("{}"))
        .unwrap();
    let (status, _, bytes) = read_response(aggregate::handle(&env.state, sse)).await;
    assert_eq!(status, 406);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"not_acceptable"})
    );
    assert!(
        env.control.calls().is_empty(),
        "no token lookup before content negotiation"
    );
    assert!(env.ingress_rows().is_empty());
}

#[tokio::test]
async fn shape_gate_401_family_is_exact_and_calls_no_control() {
    let env = Env::new();
    let cases: Vec<(Request<Body>, &'static str, &'static str)> = vec![
        (
            request(DOOR, Some(json!({"x":1}))),
            "Bearer realm=\"summrise-console\"",
            "this is the MCP door at /mcp/all; the request carried no bearer token. Send a fleet token (srm_…) as \"Authorization: Bearer …\"",
        ),
        (
            with_bearer(request(DOOR, Some(json!({"x":1}))), ""),
            "Bearer realm=\"summrise-console\"",
            "this is the MCP door at /mcp/all; the Authorization header is not a Bearer token. Send a fleet token (srm_…) as \"Authorization: Bearer …\"",
        ),
        (
            with_bearer(request(DOOR, Some(json!({"x":1}))), "not-a-credential"),
            "Bearer realm=\"summrise-console\", error=\"invalid_token\"",
            "this is the MCP door at /mcp/all; the bearer value is neither a grant nor a token this console issued. Send a fleet token (srm_…) as \"Authorization: Bearer …\"",
        ),
    ];
    for (request, challenge, message) in cases {
        let (status, headers, bytes) = reply(&env, request).await;
        assert_eq!(status, 401);
        assert_eq!(headers.get("www-authenticate").unwrap(), challenge);
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap(),
            json!({"error":"unauthorized","message": message})
        );
    }

    // Grant-shaped bearer: S3, invalid_token challenge, its own sentence.
    let envelope = json!({
        "grant": {
            "device_id": "11".repeat(32),
            "tools": ["files.read"],
            "expires_at_ms": 10,
            "allow_destructive": false,
            "nonce": "",
            "grant_epoch": 1
        },
        "signature": "22".repeat(64)
    });
    let grant_hex = hex_encode(envelope.to_string().as_bytes());
    let (status, headers, bytes) = reply(
        &env,
        with_bearer(request(DOOR, Some(json!({"x":1}))), &grant_hex),
    )
    .await;
    assert_eq!(status, 401);
    assert_eq!(
        headers.get("www-authenticate").unwrap(),
        "Bearer realm=\"summrise-console\", error=\"invalid_token\""
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"unauthorized","message":"this is the MCP door at /mcp/all; a grant is not accepted here; /mcp/all takes a fleet token"})
    );

    assert!(
        env.control.calls().is_empty(),
        "shape rows never touch control"
    );
    assert!(env.control.denied().is_empty());
    assert!(env.ingress_rows().is_empty());
    assert!(env.mcp_rows().is_empty());
}

#[tokio::test]
async fn token_refusals_t1_t4_are_exact_and_write_one_control_denial_each() {
    let cases = [
        (super::super::control::TokenRefusal::Unknown, "unknown_api_token",
         "the bearer token is not one this console issued, or it was revoked; mint a new fleet token for /mcp/all"),
        (super::super::control::TokenRefusal::Expired, "expired_api_token",
         "the bearer token has expired; mint a new fleet token for /mcp/all"),
        (super::super::control::TokenRefusal::StaleEpoch, "stale_epoch",
         "the bearer token is stale: the workspace's grants were rotated after it was minted; mint a new fleet token for /mcp/all"),
        (super::super::control::TokenRefusal::Member, "member_api_token",
         "this token's role is read-only; mint a fleet token with the operator role"),
    ];
    for (index, (refusal, detail, reason)) in cases.into_iter().enumerate() {
        let env = Env::new();
        let token = token_string(&format!("{index:x}1"));
        env.control.token_refused(&token, refusal);
        let (status, headers, bytes) = reply(
            &env,
            with_bearer(request(DOOR, Some(json!({"x":1}))), &token),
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
                "error": "unauthorized",
                "message": format!("this is the MCP door at /mcp/all; {reason}")
            })
        );
        assert_eq!(
            env.control.denied(),
            vec![(None, detail.to_owned())],
            "one control denied row, T{index} detail"
        );
        assert!(env.ingress_rows().is_empty());
        assert!(env.mcp_rows().is_empty());
        assert!(env.inspect_used().is_empty());
    }
}

/// Local helper to read the fake's used tokens.
trait UsedExt {
    fn inspect_used(&self) -> Vec<String>;
}
impl UsedExt for Env {
    fn inspect_used(&self) -> Vec<String> {
        self.control.used()
    }
}

#[tokio::test]
async fn a_device_token_at_the_aggregate_door_is_t5_wrong_door_with_one_control_denial() {
    let env = Env::new();
    let token = token_string("b1");
    env.control.token(
        &token,
        super::device_facts("tok-dev", &env.target, &["files.read"]),
    );
    let (status, headers, bytes) = reply(
        &env,
        with_bearer(request(DOOR, Some(json!({"x":1}))), &token),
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
            "error": "unauthorized",
            "message": "this is the MCP door at /mcp/all; this token is for /mcp/bbbbbbbbbbbb…; /mcp/all takes a fleet token"
        })
    );
    assert_eq!(
        env.control.denied(),
        vec![(
            Some("tok-dev".to_owned()),
            "not_an_aggregate_token".to_owned()
        )]
    );
    assert!(env.control.used().is_empty());
    assert!(env.ingress_rows().is_empty());
}

#[tokio::test]
async fn initialize_is_local_with_the_entry_name_and_the_scope_in_token_order() {
    let env = Env::new();
    let second = device("dd", "ee", Some("Delta"));
    *env.control.scoped.lock().unwrap() = vec![env.target.clone(), second.clone()];
    let token = armed(&env, "c1", &["files.read"]);
    let (status, body) = reply_json(
        &env,
        with_bearer(
            request(
                DOOR,
                Some(json!({"jsonrpc":"2.0","id":42,"method":"initialize","params":{}})),
            ),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["jsonrpc"], "2.0");
    assert_eq!(body["id"], 42);
    assert_eq!(body["result"]["protocolVersion"], PROTOCOL_VERSION);
    assert_eq!(
        body["result"]["capabilities"]["tools"]["listChanged"],
        false
    );
    assert_eq!(body["result"]["serverInfo"]["name"], "summrise-entry");
    assert_eq!(body["result"]["serverInfo"]["version"], "9.9.9");
    assert!(body["result"]["instructions"].as_str().unwrap().contains(
        "2 Summrise device(s): bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
    ));
    assert_eq!(env.control.used(), vec!["tok-1".to_owned()]);
    assert!(env.dialer.calls().is_empty());
    assert!(env.ingress_rows().is_empty());
    assert!(env.mcp_rows().is_empty());
}

#[tokio::test]
async fn ping_notification_unknown_method_and_bad_envelopes_are_local() {
    let env = Env::new();
    let token = armed(&env, "d1", &["files.read"]);

    let (status, body) = reply_json(
        &env,
        with_bearer(
            request(
                DOOR,
                Some(json!({"jsonrpc":"2.0","id":"p1","method":"ping"})),
            ),
            &token,
        ),
    )
    .await;
    assert_eq!(
        (status, body),
        (200, json!({"jsonrpc":"2.0","id":"p1","result":{}}))
    );

    let (status, _, bytes) = reply(
        &env,
        with_bearer(
            request(DOOR, Some(json!({"jsonrpc":"2.0","method":"ping"}))),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 202);
    assert!(bytes.is_empty(), "a notification answers empty 202");

    let (status, body) = reply_json(
        &env,
        with_bearer(
            request(
                DOOR,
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

    // Malformed JSON: 400 -32700.
    let raw = Request::builder()
        .method("POST")
        .uri(DOOR)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from("{not json"))
        .unwrap();
    let (status, body) = reply_json(&env, raw).await;
    assert_eq!(status, 400);
    assert_eq!(
        body,
        json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"parse error"}})
    );

    // Wrong jsonrpc version / batch array: 400 -32600 id null.
    for bad in [json!({"jsonrpc":"1.0","id":1,"method":"ping"}), json!([])] {
        let (status, body) = reply_json(&env, with_bearer(request(DOOR, Some(bad)), &token)).await;
        assert_eq!(status, 400);
        assert_eq!(
            body,
            json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"invalid request"}})
        );
    }
    assert!(env.dialer.calls().is_empty());
    assert!(env.ingress_rows().is_empty());
    assert!(env.mcp_rows().is_empty());
}

#[tokio::test]
async fn tools_list_with_no_online_device_is_a_200_jsonrpc_error_with_retry_hint_and_no_row() {
    let env = Env::new();
    *env.control.online.lock().unwrap() = None;
    let token = armed(&env, "e1", &["files.read"]);
    let (status, _headers, bytes) = reply(
        &env,
        with_bearer(
            request(
                DOOR,
                Some(json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}})),
            ),
            &token,
        ),
    )
    .await;
    // HTTP 200 so an MCP client surfaces the JSON-RPC error instead of a transport failure.
    assert_eq!(status, 200);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "error": {
                "code": -32000,
                "message": "no machine in this token's fleet is connected; connect one of them, then try again",
                "data": {
                    "code": "devices not connected",
                    "retryable": true,
                    "retry_after_ms": 1000
                }
            }
        })
    );
    assert!(env.dialer.calls().is_empty());
    assert!(env.ingress_rows().is_empty());
    assert!(env.mcp_rows().is_empty());
}

#[tokio::test]
async fn tools_list_forwards_strips_groups_filters_permits_adds_device_and_aliases() {
    let env = Env::new();
    // Two devices in scope: the injected device argument is required.
    let second = device("dd", "ee", Some("Delta"));
    *env.control.scoped.lock().unwrap() = vec![env.target.clone(), second];
    env.dialer.set_reply(Ok(tools_body(&[
        "runs.exec",
        "files.read",
        "files.write",
        "txn.begin",
    ])));
    let token = armed(&env, "f1", &["files.read", "runs.exec"]);
    let (status, body) = reply_json(
        &env,
        with_bearer(
            request(
                DOOR,
                Some(json!({
                    "jsonrpc":"2.0","id":5,"method":"tools/list",
                    "params":{"capability":"runs","capabilities":["files"]}
                })),
            ),
            &token,
        ),
    )
    .await;
    // "runs" is present; "files" is present; both groups survive.
    assert_eq!(status, 200);
    let names: Vec<&str> = body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec!["runs.exec", "files.read", "runs_exec", "files_read"]
    );
    // device argument injected and required (2 in scope).
    for tool in body["result"]["tools"].as_array().unwrap() {
        assert_eq!(tool["inputSchema"]["required"], json!(["device"]));
        assert!(tool["inputSchema"]["properties"]["device"]["description"]
            .as_str()
            .unwrap()
            .contains("bbbbbbbb"));
    }

    // The forwarded request has the entry-only filter members removed.
    let calls = env.dialer.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].target, env.target.peer_id);
    assert_eq!(calls[0].caller, "grant");
    assert!(calls[0].mcp["params"].get("capability").is_none());
    assert!(calls[0].mcp["params"].get("capabilities").is_none());
    assert_eq!(calls[0].mcp["method"], "tools/list");

    // Exactly one ingress row (target peer) + one mcp row (wire id), sharing the trace.
    let ingress = env.ingress_rows();
    assert_eq!(ingress.len(), 1);
    assert_eq!(ingress[0]["kind"], "entry_route");
    assert_eq!(ingress[0]["route"], "mcp.aggregate");
    assert_eq!(ingress[0]["target"], env.target.peer_id);
    assert_eq!(ingress[0]["status"], 200);
    assert_eq!(ingress[0]["trace"], calls[0].trace);
    assert_eq!(ingress[0]["trace"].as_str().unwrap().len(), 32);
    let rows = env.mcp_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["caller"], "client");
    assert_eq!(rows[0]["token_id"], "tok-1");
    assert_eq!(rows[0]["device_id"], env.target.wire_id);
    assert_eq!(rows[0]["trace"], calls[0].trace);
    assert_eq!(rows[0]["status"], 200);
    assert!(rows[0].get("tool").is_none());
    // The verified route is recorded as a directory holder fact.
    assert!(directory_has(&env, &env.target.peer_id));
}

#[tokio::test]
async fn tools_list_unknown_capability_group_is_200_minus_32602_after_one_forward() {
    let env = Env::new();
    env.dialer
        .set_reply(Ok(tools_body(&["files.read", "runs.exec"])));
    let token = armed(&env, "g1", &["files.read", "runs.exec"]);
    let (status, body) = reply_json(
        &env,
        with_bearer(
            request(
                DOOR,
                Some(json!({"jsonrpc":"2.0","id":6,"method":"tools/list","params":{"capability":"memory"}})),
            ),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["id"], 6);
    assert_eq!(body["error"]["code"], -32602);
    assert_eq!(
        body["error"]["message"],
        "invalid params: unknown capability `memory`; this endpoint advertises: files, runs"
    );
    assert_eq!(env.dialer.calls().len(), 1);
    assert_eq!(env.ingress_rows().len(), 1);
    assert_eq!(env.ingress_rows()[0]["status"], 200);
    assert_eq!(env.mcp_rows().len(), 1);
    assert_eq!(env.mcp_rows()[0]["status"], 200);
}

#[tokio::test]
async fn tools_list_malformed_group_filter_is_local_200_minus_32602_with_no_row() {
    let env = Env::new();
    let token = armed(&env, "h1", &["files.read"]);
    let (status, body) = reply_json(
        &env,
        with_bearer(
            request(
                DOOR,
                Some(
                    json!({"jsonrpc":"2.0","id":7,"method":"tools/list","params":{"capability":1}}),
                ),
            ),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["error"]["code"], -32602);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("non-empty string"));
    assert!(env.dialer.calls().is_empty());
    assert!(env.ingress_rows().is_empty());
    assert!(env.mcp_rows().is_empty());
}

#[tokio::test]
async fn tools_list_over_1024_tools_is_a_200_jsonrpc_bad_gateway_with_one_row_and_no_partial_list()
{
    let env = Env::new();
    let tools: Vec<String> = (0..1025).map(|index| format!("files.t{index}")).collect();
    let names: Vec<&str> = tools.iter().map(String::as_str).collect();
    env.dialer.set_reply(Ok(tools_body(&names)));
    let token = armed(&env, "i1", &["files.read"]);
    let (status, _, bytes) = reply(
        &env,
        with_bearer(
            request(
                DOOR,
                Some(json!({"jsonrpc":"2.0","id":8,"method":"tools/list","params":{}})),
            ),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    let body = serde_json::from_slice::<Value>(&bytes).unwrap();
    assert_eq!(body["id"], 8);
    assert_eq!(body["error"]["code"], -32000);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("could not trust"));
    assert_eq!(body["error"]["data"]["code"], "bad_gateway");
    assert_eq!(body["error"]["data"]["target"], env.target.wire_id);
    assert_eq!(env.dialer.calls().len(), 1);
    assert_eq!(env.ingress_rows().len(), 1);
    assert_eq!(env.ingress_rows()[0]["status"], 502);
    assert_eq!(env.mcp_rows().len(), 1);
    assert_eq!(env.mcp_rows()[0]["status"], 502);
}

#[tokio::test]
async fn tools_list_target_jsonrpc_error_passes_through_200_unshaped() {
    let env = Env::new();
    env.dialer.set_reply(Ok(
        json!({"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"method not found"}}),
    ));
    let token = armed(&env, "j1", &["files.read"]);
    let (status, body) = reply_json(
        &env,
        with_bearer(
            request(
                DOOR,
                Some(json!({"jsonrpc":"2.0","id":9,"method":"tools/list","params":{}})),
            ),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(
        body,
        json!({"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"method not found"}})
    );
    assert_eq!(env.ingress_rows().len(), 1);
    assert_eq!(env.mcp_rows().len(), 1);
}

#[tokio::test]
async fn tools_call_resolves_rewrites_the_alias_forwards_without_device_and_writes_one_row() {
    let env = Env::new();
    env.dialer.set_reply(Ok(json!({
        "jsonrpc":"2.0","id":11,
        "result":{"content":[{"type":"text","text":"ran"}],"isError":false}
    })));
    let token = armed(&env, "k1", &["runs.exec"]);
    env.control.resolutions.lock().unwrap().insert(
        env.target.wire_id.clone(),
        Resolution::Resolved(env.target.clone()),
    );
    let (status, body) = reply_json(
        &env,
        with_bearer(
            request(
                DOOR,
                Some(json!({
                    "jsonrpc":"2.0","id":11,"method":"tools/call",
                    "params":{"name":"runs_exec","arguments":{"device": env.target.wire_id, "command":"true"}}
                })),
            ),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["result"]["content"][0]["text"], "ran");
    let calls = env.dialer.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].mcp["params"]["name"], "runs.exec",
        "alias rewritten to the device tool"
    );
    assert!(
        calls[0].mcp["params"]["arguments"].get("device").is_none(),
        "device removed before forwarding"
    );
    assert_eq!(calls[0].mcp["params"]["arguments"]["command"], "true");

    let ingress = env.ingress_rows();
    assert_eq!(ingress.len(), 1);
    assert_eq!(ingress[0]["route"], "mcp.aggregate");
    assert_eq!(ingress[0]["target"], env.target.peer_id);
    assert_eq!(ingress[0]["status"], 200);
    let rows = env.mcp_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["tool"], "runs.exec");
    assert_eq!(rows[0]["token_id"], "tok-1");
    assert_eq!(rows[0]["caller"], "client");
    assert_eq!(rows[0]["device_id"], env.target.wire_id);
    assert_eq!(rows[0]["trace"], ingress[0]["trace"]);
}

#[tokio::test]
async fn tools_call_omitted_device_defaults_to_the_only_scoped_device_and_refuses_otherwise() {
    let env = Env::new();
    let token = armed(&env, "l1", &["files.read"]);
    // One device in scope: omitted device defaults to it, forwarded without the argument.
    env.dialer
        .set_reply(Ok(json!({"jsonrpc":"2.0","id":1,"result":{"content":[]}})));
    env.control.resolutions.lock().unwrap().insert(
        env.target.wire_id.clone(),
        Resolution::Resolved(env.target.clone()),
    );
    let (status, _) = reply_json(
        &env,
        with_bearer(
            request(DOOR, Some(json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"files.read","arguments":{}}}))),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(env.dialer.calls()[0].mcp["params"]["name"], "files.read");

    // Two devices in scope: omitted device is refused as a 200 -32602 JSON-RPC error, with a denied
    // row recorded at 400 and no ingress row.
    let env2 = Env::new();
    let second = device("dd", "ee", Some("Delta"));
    *env2.control.scoped.lock().unwrap() = vec![env2.target.clone(), second];
    let token2 = armed(&env2, "l2", &["files.read"]);
    let (status, body) = reply_json(
        &env2,
        with_bearer(
            request(DOOR, Some(json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"files.read","arguments":{}}}))),
            &token2,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["error"]["code"], -32602);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("this token reaches 2 devices"));
    assert_eq!(env2.denied_rows().len(), 1);
    assert_eq!(env2.denied_rows()[0]["detail"], "missing_device");
    assert_eq!(env2.denied_rows()[0]["status"], 400);
    assert_eq!(env2.denied_rows()[0]["token_id"], "tok-1");
    assert!(env2.dialer.calls().is_empty());
    assert!(env2.ingress_rows().is_empty());

    // Invalid device value (empty) is refused the same way.
    let (status, body) = reply_json(
        &env,
        with_bearer(
            request(DOOR, Some(json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"files.read","arguments":{"device":""}}}))),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(
        body["error"]["message"],
        "invalid params: tools/call requires params.arguments.device"
    );
}

#[tokio::test]
async fn resolution_anti_oracle_unknown_out_of_scope_and_revoked_are_byte_identical_200_jsonrpc_errors(
) {
    let requested = "missing-device";
    type Recorded = (Vec<u8>, Vec<(Option<String>, String)>);
    let mut raw: Vec<Recorded> = Vec::new();
    for (index, resolution) in [
        Resolution::Unknown,
        Resolution::OutOfScope,
        Resolution::Revoked,
    ]
    .into_iter()
    .enumerate()
    {
        let env = Env::new();
        let token = armed(&env, &format!("m{index}1"), &["files.read"]);
        env.control
            .resolutions
            .lock()
            .unwrap()
            .insert(requested.to_owned(), resolution);
        let (status, _, bytes) = reply(
            &env,
            with_bearer(
                request(DOOR, Some(json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"files.read","arguments":{"device":requested}}}))),
                &token,
            ),
        )
        .await;
        assert_eq!(status, 200);
        raw.push((bytes.to_vec(), env.control.denied()));
    }
    // Same body bytes regardless of which of the three control answers came back.
    assert_eq!(raw[0].0, raw[1].0);
    assert_eq!(raw[1].0, raw[2].0);
    let body: Value = serde_json::from_slice(&raw[0].0).unwrap();
    assert_eq!(body["error"]["code"], -32602);
    assert_eq!(
        body["error"]["message"],
        "unknown device: missing-device is not in this console's fleet; check the id on the Machines page"
    );
    assert_eq!(body["error"]["data"], json!({"device":"missing-device"}));
    for (index, (_, denied)) in raw.iter().enumerate() {
        let expected = match index {
            0 => "unknown_device",
            1 => "device_not_permitted",
            _ => "revoked_peer",
        };
        assert_eq!(
            denied,
            &vec![(Some("tok-1".to_owned()), expected.to_owned())]
        );
    }
}

#[tokio::test]
async fn resolution_ambiguous_policy_and_ambiguous_service_render_200_minus_32001_with_denials() {
    let env = Env::new();
    let token = armed(&env, "n1", &["files.read"]);

    let mut ambiguous = env.target.clone();
    ambiguous.name = Some("Dup".to_owned());
    let second = device("dd", "ee", Some("Dup"));
    env.control.resolutions.lock().unwrap().insert(
        "Dup".to_owned(),
        Resolution::Ambiguous(vec![ambiguous, second]),
    );
    let (status, body) = reply_json(
        &env,
        with_bearer(
            request(DOOR, Some(json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"files.read","arguments":{"device":"Dup"}}}))),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["error"]["code"], -32001);
    assert_eq!(body["error"]["data"]["next"]["action"], "use_machine_id");
    assert_eq!(
        env.control.denied(),
        vec![(Some("tok-1".to_owned()), "device_not_permitted".to_owned())]
    );

    let env = Env::new();
    let token = armed(&env, "n2", &["files.read"]);
    env.control.resolutions.lock().unwrap().insert(
        env.target.wire_id.clone(),
        Resolution::PolicyDenied {
            workspace_mismatch: false,
        },
    );
    let (status, body) = reply_json(
        &env,
        with_bearer(
            request(DOOR, Some(json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"files.read","arguments":{"device": env.target.wire_id}}}))),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["error"]["code"], -32001);
    assert_eq!(
        body["error"]["message"],
        format!("device {} is not permitted by this workspace's policy; an admin can grant it on the workspace page", env.target.wire_id)
    );
    assert_eq!(body["error"]["data"], json!({"device": env.target.wire_id}));
    assert_eq!(
        env.control.denied(),
        vec![(
            Some("tok-1".to_owned()),
            "workspace_policy_denied".to_owned()
        )]
    );

    let env = Env::new();
    let token = armed(&env, "n3", &["files.read"]);
    let second = device("dd", "ee", Some("Delta"));
    let uri = "mcp://runs.exec";
    env.control.resolutions.lock().unwrap().insert(
        uri.to_owned(),
        Resolution::AmbiguousService(vec![env.target.clone(), second]),
    );
    let (status, body) = reply_json(
        &env,
        with_bearer(
            request(DOOR, Some(json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"files.read","arguments":{"device":uri}}}))),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["error"]["code"], -32001);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("a service offered by more than one machine"));
    assert_eq!(body["error"]["data"]["service"]["name"], "runs.exec");
    assert_eq!(body["error"]["data"]["next"]["action"], "use_machine_id");
    assert_eq!(
        env.control.denied(),
        vec![(Some("tok-1".to_owned()), "device_not_permitted".to_owned())]
    );
    assert!(env.dialer.calls().is_empty());
    assert!(env.ingress_rows().is_empty());
}

#[tokio::test]
async fn wrong_door_and_malformed_uri_are_200_minus_32602_denied_pre_control() {
    let env = Env::new();
    let token = armed(&env, "o1", &["files.read"]);
    let (status, body) = reply_json(
        &env,
        with_bearer(
            request(DOOR, Some(json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"files.read","arguments":{"device":"panel://dev"}}}))),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["error"]["code"], -32602);
    assert_eq!(
        body["error"]["message"],
        "panel:// addresses the device panel; pass mcp:// or a device id/name"
    );
    assert_eq!(body["error"]["data"]["service"]["scheme"], "panel");
    assert_eq!(env.denied_rows().len(), 1);
    assert_eq!(env.denied_rows()[0]["detail"], "wrong_door");
    assert_eq!(env.denied_rows()[0]["status"], 400);
    assert_eq!(env.denied_rows()[0]["device_id"], "panel://dev");
    assert!(env
        .control
        .calls()
        .iter()
        .all(|call| !call.starts_with("resolve")));

    let env = Env::new();
    let token = armed(&env, "o2", &["files.read"]);
    let (status, body) = reply_json(
        &env,
        with_bearer(
            request(DOOR, Some(json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"files.read","arguments":{"device":"mcp://"}}}))),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["error"]["code"], -32602);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .starts_with("invalid service URI mcp://:"));
    assert_eq!(env.denied_rows()[0]["detail"], "service_uri");
    assert!(env.ingress_rows().is_empty());
}

#[tokio::test]
async fn tools_call_to_the_hub_itself_uses_self_execution_with_one_row_and_no_dial() {
    let env = Env::new();
    let hub_device = DeviceRef {
        wire_id: "dd".repeat(32),
        name: Some("Hub".to_owned()),
        peer_id: env.own_peer.clone(),
    };
    env.control.scoped.lock().unwrap().push(hub_device.clone());
    env.control.resolutions.lock().unwrap().insert(
        hub_device.wire_id.clone(),
        Resolution::Resolved(hub_device.clone()),
    );
    let token = armed(&env, "p1", &["files.read"]);
    let (status, body) = reply_json(
        &env,
        with_bearer(
            request(DOOR, Some(json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"files.read","arguments":{"device":hub_device.wire_id}}}))),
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
    assert_eq!(ingress[0]["route"], "mcp.aggregate");
    assert_eq!(
        ingress[0]["target"], env.own_peer,
        "self ingress target is own peer"
    );
    assert_eq!(ingress[0]["trace"], self_calls[0].trace);
    let rows = env.mcp_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["device_id"], hub_device.wire_id);
    assert_eq!(rows[0]["trace"], self_calls[0].trace);
}

#[tokio::test]
async fn overdial_frame_budget_is_a_200_tool_error_with_no_row_and_no_dial() {
    let env = Env::new();
    let token = armed(&env, "q1", &["files.read"]);
    env.control.resolutions.lock().unwrap().insert(
        env.target.wire_id.clone(),
        Resolution::Resolved(env.target.clone()),
    );
    let huge = "x".repeat(1024 * 1024 + 1024);
    let (status, _, bytes) = reply(
        &env,
        with_bearer(
            request(
                DOOR,
                Some(json!({
                    "jsonrpc":"2.0","id":5,"method":"tools/call",
                    "params":{"name":"files.read","arguments":{"device": env.target.wire_id, "pad": huge}}
                })),
            ),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    let body = serde_json::from_slice::<Value>(&bytes).unwrap();
    assert_eq!(body["result"]["isError"], true);
    let text = body["result"]["content"][0]["text"]
        .as_str()
        .expect("a text tool error");
    assert!(text.contains("too large for one mesh frame"), "{text}");
    assert!(text.contains("nothing was sent"), "{text}");
    assert!(
        env.dialer.calls().is_empty(),
        "budget failure dials nothing"
    );
    assert!(
        env.ingress_rows().is_empty(),
        "budget failure writes no ingress row"
    );
    assert!(
        env.mcp_rows().is_empty(),
        "budget failure writes no mcp row"
    );
    assert!(
        env.control.calls().iter().any(|call| call == "prepare"),
        "the child grant was prepared before measuring"
    );
}

#[tokio::test]
async fn dial_failure_is_a_200_tool_error_with_one_ingress_502_row_and_no_target_pair() {
    let env = Env::new();
    let token = armed(&env, "r1", &["files.read"]);
    env.control.resolutions.lock().unwrap().insert(
        env.target.wire_id.clone(),
        Resolution::Resolved(env.target.clone()),
    );
    env.dialer.set_reply(Err(()));
    let (status, _, bytes) = reply(
        &env,
        with_bearer(
            request(DOOR, Some(json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"files.read","arguments":{"device": env.target.wire_id}}}))),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    let body = serde_json::from_slice::<Value>(&bytes).unwrap();
    assert_eq!(body["result"]["isError"], true);
    let text = body["result"]["content"][0]["text"]
        .as_str()
        .expect("a text tool error");
    assert!(text.contains("may or may not have run"), "{text}");
    let ingress = env.ingress_rows();
    assert_eq!(ingress.len(), 1);
    assert_eq!(ingress[0]["status"], 502);
    assert_eq!(ingress[0]["bytes"], 0);
    assert_eq!(ingress[0]["route"], "mcp.aggregate");
    let rows = env.mcp_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["status"], 502);
    assert_eq!(rows[0]["trace"], ingress[0]["trace"]);
}

#[tokio::test]
async fn a_broken_peer_answer_is_a_200_tool_error_with_one_502_row() {
    let env = Env::new();
    let token = armed(&env, "s1", &["files.read"]);
    env.control.resolutions.lock().unwrap().insert(
        env.target.wire_id.clone(),
        Resolution::Resolved(env.target.clone()),
    );
    env.dialer.set_raw_payload(json!({"id": 1}));
    let (status, _, bytes) = reply(
        &env,
        with_bearer(
            request(DOOR, Some(json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"files.read","arguments":{"device": env.target.wire_id}}}))),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    let body = serde_json::from_slice::<Value>(&bytes).unwrap();
    assert_eq!(body["result"]["isError"], true);
    assert_eq!(env.ingress_rows().len(), 1);
    assert_eq!(env.ingress_rows()[0]["status"], 502);
    assert_eq!(env.mcp_rows().len(), 1);
}

#[tokio::test]
async fn inbound_body_over_8_mib_is_413_after_auth_with_no_row() {
    let env = Env::new();
    let token = armed(&env, "t1", &["files.read"]);
    let huge = "x".repeat(MAX_BODY_BYTES + 1024);
    let body = format!(r#"{{"jsonrpc":"2.0","id":1,"method":"ping","pad":"{huge}"}}"#);
    let raw = Request::builder()
        .method("POST")
        .uri(DOOR)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(body))
        .unwrap();
    let (status, _, bytes) = reply(&env, raw).await;
    assert_eq!(status, 413);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"error":"payload_too_large"})
    );
    assert_eq!(
        env.control.used(),
        vec!["tok-1".to_owned()],
        "auth ran before the body bound"
    );
    assert!(env.dialer.calls().is_empty());
    assert!(env.ingress_rows().is_empty());
}

/// A backend failure the gateway cannot carry out must reach an MCP client as a readable tool
/// error. A bare HTTP 502/503 is rendered by the DSH client as `CLIENT_HTTP_NOT_IMPLEMENTED`, which
/// hides both the machine and what happened.
#[tokio::test]
async fn a_dial_failure_is_a_200_tool_error_that_names_the_machine_and_the_uncertain_outcome() {
    let env = Env::new();
    let token = armed(&env, "r2", &["files.read"]);
    env.control.resolutions.lock().unwrap().insert(
        env.target.wire_id.clone(),
        Resolution::Resolved(env.target.clone()),
    );
    env.dialer.set_reply(Err(()));
    let (status, body) = reply_json(
        &env,
        with_bearer(
            request(DOOR, Some(json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"files.read","arguments":{"device": env.target.wire_id}}}))),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["id"], 6);
    assert_eq!(body["result"]["isError"], true);
    let text = body["result"]["content"][0]["text"]
        .as_str()
        .expect("a text tool error");
    assert!(
        text.contains("Beta"),
        "the message names the machine: {text}"
    );
    assert!(
        text.contains("may or may not have run"),
        "the message is honest about a dial that may have delivered the call: {text}"
    );
    // The audit keeps the transport outcome, so Activity still shows the failed dial.
    assert_eq!(env.ingress_rows().len(), 1);
    assert_eq!(env.ingress_rows()[0]["status"], 502);
    assert_eq!(env.mcp_rows()[0]["status"], 502);
}

/// A route that could not be prepared means the target was never dialled: the error says so
/// instead of inviting an uncertain retry.
#[tokio::test]
async fn a_prepare_refusal_is_a_200_tool_error_that_says_no_tool_ran() {
    let env = Env::new();
    let token = armed(&env, "r3", &["files.read"]);
    env.control.resolutions.lock().unwrap().insert(
        env.target.wire_id.clone(),
        Resolution::Resolved(env.target.clone()),
    );
    *env.control.prepare_override.lock().unwrap() = Some(Err(PrepareRefusal::Unavailable));
    let (status, body) = reply_json(
        &env,
        with_bearer(
            request(DOOR, Some(json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"files.read","arguments":{"device": env.target.wire_id}}}))),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["result"]["isError"], true);
    let text = body["result"]["content"][0]["text"]
        .as_str()
        .expect("a text tool error");
    assert!(
        text.contains("Beta"),
        "the message names the machine: {text}"
    );
    assert!(
        text.contains("No tool ran"),
        "the message says nothing ran: {text}"
    );
    assert!(
        text.contains("Retry in about 1 second"),
        "the message gives a next action: {text}"
    );
    // The client-facing error is actionable: a closed code, retry advice, the target, a trace
    // that joins the stage row, and the plain fact that no tool ran.
    let data = &body["result"]["structuredContent"];
    assert_eq!(data["code"], "unavailable");
    assert_eq!(data["cause"], "unavailable");
    assert_eq!(data["target"], env.target.wire_id);
    assert_eq!(data["retryable"], true);
    assert_eq!(data["retry_after_ms"], 1_000);
    assert_eq!(data["may_have_run"], false);
    let trace = data["trace"]
        .as_str()
        .expect("the refusal carries its trace");
    assert_eq!(trace.len(), 32, "a 32-hex trace: {trace}");
    assert!(env.dialer.calls().is_empty());
    assert!(
        env.ingress_rows().is_empty(),
        "no entry_route row for a pre-dial refusal"
    );
    // The gateway still records what it spent resolving the target, so a slow lookup is visible
    // even when it ends in a refusal instead of a call.
    let stages = env.stage_rows();
    assert_eq!(stages.len(), 1, "one gateway mcp_stage row: {stages:?}");
    assert_eq!(stages[0]["kind"], "mcp_stage");
    assert_eq!(stages[0]["side"], "gateway");
    assert_eq!(stages[0]["status"], 503);
    assert_eq!(stages[0]["cause"], "unavailable");
    assert_eq!(
        stages[0]["trace"], trace,
        "the stage row joins the error data trace"
    );
    assert_eq!(stages[0]["tool"], "files.read");
    assert_eq!(stages[0]["target"], env.target.peer_id);
    assert!(stages[0]["auth_ms"].as_u64().is_some());
    assert!(stages[0]["lookup_ms"].as_u64().is_some());
    assert!(stages[0]["prepare_ms"].as_u64().is_some());
}

/// A route lookup that takes longer than the retired 3 s broker cap must not turn a reachable
/// target into a 3 s opaque 503: the forwarding path waits for the lookup (the control broker
/// caps its own lookup at 5 s and serves cached candidates first) and records how long it held
/// the call. A real 4.2 s sleep is used so the assertion is about wall-clock behaviour, not a
/// fake-clock artefact.
#[tokio::test]
async fn a_four_second_route_lookup_is_not_cut_into_a_three_second_503() {
    let env = Env::new();
    let token = armed(&env, "r4", &["files.read"]);
    env.control.resolutions.lock().unwrap().insert(
        env.target.wire_id.clone(),
        Resolution::Resolved(env.target.clone()),
    );
    env.dialer
        .set_reply(Ok(json!({"jsonrpc":"2.0","id":1,"result":{"content":[]}})));
    *env.control.prepare_delay.lock().unwrap() = Some(std::time::Duration::from_millis(4_200));
    let started = std::time::Instant::now();
    let (status, body) = reply_json(
        &env,
        with_bearer(
            request(DOOR, Some(json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"files.read","arguments":{"device": env.target.wire_id}}}))),
            &token,
        ),
    )
    .await;
    let elapsed = started.elapsed();
    assert_eq!(status, 200, "a slow lookup is not a 3 s 503: {body}");
    assert_ne!(body["result"]["isError"], true, "the tool ran: {body}");
    assert!(
        elapsed >= std::time::Duration::from_millis(4_000),
        "the lookup actually took its time: {elapsed:?}"
    );
    assert_eq!(
        env.dialer.calls().len(),
        1,
        "the target was dialled after the lookup finished"
    );
    let rows = env.ingress_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["status"], 200);
    assert!(
        rows[0]["stages"]["prepare_ms"].as_u64().unwrap_or(0) >= 4_000,
        "the stage row exposes the slow lookup: {}",
        rows[0]["stages"]
    );
    assert!(
        env.stage_rows().is_empty(),
        "a successful call writes no gateway refusal stage"
    );
}

/// `tools/list` cannot answer with a tool result, so the same backend failure arrives as a
/// JSON-RPC server error with the machine and retry hint in `data`.
#[tokio::test]
async fn a_tools_list_backend_failure_is_a_200_jsonrpc_error_with_machine_and_retry_hint() {
    let env = Env::new();
    let token = armed(&env, "l9", &["files.read"]);
    *env.control.prepare_override.lock().unwrap() = Some(Err(PrepareRefusal::Unavailable));
    let (status, body) = reply_json(
        &env,
        with_bearer(
            request(
                DOOR,
                Some(json!({"jsonrpc":"2.0","id":9,"method":"tools/list","params":{}})),
            ),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["id"], 9);
    assert_eq!(body["error"]["code"], -32000);
    let text = body["error"]["message"].as_str().expect("a message");
    assert!(
        text.contains("Beta"),
        "the message names the machine: {text}"
    );
    assert!(
        text.contains("Retry in about 1 second"),
        "the message gives a next action: {text}"
    );
    assert_eq!(body["error"]["data"]["code"], "unavailable");
    assert_eq!(body["error"]["data"]["cause"], "unavailable");
    assert_eq!(body["error"]["data"]["retryable"], true);
    assert_eq!(body["error"]["data"]["retry_after_ms"], 1000);
    assert_eq!(body["error"]["data"]["target"], env.target.wire_id);
    assert_eq!(body["error"]["data"]["may_have_run"], false);
    let trace = body["error"]["data"]["trace"]
        .as_str()
        .expect("a list refusal carries a trace");
    assert_eq!(trace.len(), 32);
    let stages = env.stage_rows();
    assert_eq!(stages.len(), 1);
    assert_eq!(stages[0]["trace"], trace);
    assert_eq!(stages[0]["status"], 503);
}

/// A broken target answer is not retryable in the same way as an offline machine: the error
/// still reaches the client as a tool error and points at the machine's version.
#[tokio::test]
async fn a_broken_target_answer_is_a_200_tool_error_naming_the_bad_answer() {
    let env = Env::new();
    let token = armed(&env, "s2", &["files.read"]);
    env.control.resolutions.lock().unwrap().insert(
        env.target.wire_id.clone(),
        Resolution::Resolved(env.target.clone()),
    );
    env.dialer.set_raw_payload(json!({"id": 1}));
    let (status, body) = reply_json(
        &env,
        with_bearer(
            request(DOOR, Some(json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"files.read","arguments":{"device": env.target.wire_id}}}))),
            &token,
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["result"]["isError"], true);
    let text = body["result"]["content"][0]["text"]
        .as_str()
        .expect("a text tool error");
    assert!(
        text.contains("Beta"),
        "the message names the machine: {text}"
    );
    assert!(
        text.contains("could not trust"),
        "the message says the answer was unusable: {text}"
    );
    assert_eq!(env.ingress_rows()[0]["status"], 502);
}

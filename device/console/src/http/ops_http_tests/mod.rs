use super::aggregate_resolution::{device_resolution_refusal, DeviceResolution};
use super::mesh::{join_in_order, readiness_body, Readiness};
use super::ops::{self, capability::Refusal};
use super::*;
use axum::body::Body;
use axum::http::Request;
use std::os::unix::fs::PermissionsExt;
use tower::ServiceExt;

mod audit_denial;
mod frame_relay;
mod frames_queries;
mod mesh_records;
mod mesh_state;
mod panel_door;
mod route_table;
mod wire_errors;

fn test_device_id() -> String {
    let key = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
    crate::hex::encode(&key.verifying_key().to_bytes())
}

/// A real console loaded from a throwaway data dir — no network, no edge, no env flag.
pub(super) fn real_console() -> Console {
    real_console_with_frames(None)
}

/// The same console, with a frame upstream (and a grant-mode credential) configured, so the
/// pre-upgrade frame checks are reachable.
fn real_console_with_frames(upstream: Option<&str>) -> Console {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("m0-t4-router-{unique}"));
    std::fs::create_dir_all(&dir).unwrap();
    let token = dir.join("operator.token");
    let key = dir.join("grant.key");
    for (path, secret) in [(&token, "11".repeat(32)), (&key, "22".repeat(32))] {
        std::fs::write(path, secret).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let config = Config {
        operator_token_file: token,
        grant_key_file: key,
        data: dir.clone(),
        bind: "127.0.0.1".parse().unwrap(),
        port: 0,
        access: None,
        trusted_proxy: None,
        ops_policy: OpsPolicy::default(),
        mesh_broker: None,
        mesh_broker_trust: summrise_mesh::BrokerTrust::default(),
        ops_frame_upstream: upstream.map(str::to_owned),
        ops_device_token_file: None,
        ops_frame_device: upstream.map(|_| "ab".repeat(32)),
        version: "m0-t4-test".to_owned(),
        entry_listener: false,
    };
    Console::load_with_clock(&config, || 1_000).unwrap()
}

/// A real, live operator session is the credential. A client-supplied capability header is
/// never enough to authenticate an ops request.
async fn session_bearer(console: &Console) -> HeaderValue {
    let (_session, token) = new_session(
        &console.inner,
        "token",
        &console.inner.workspace_id(),
        Role::Admin,
        PrincipalId::OWNER,
    )
    .await;
    HeaderValue::from_str(&format!("Bearer {}", crate::hex::encode(&token))).unwrap()
}

/// The same bearer for a chosen role and workspace: the admin guard is a role AND a
/// workspace check, so a test must be able to present each half.
async fn session_bearer_as(console: &Console, role: Role, workspace: WorkspaceId) -> HeaderValue {
    let (_session, token) = new_session(
        &console.inner,
        "token",
        &workspace,
        role,
        PrincipalId::OWNER,
    )
    .await;
    HeaderValue::from_str(&format!("Bearer {}", crate::hex::encode(&token))).unwrap()
}

/// One of the console's records, oldest first: the read the integration tests make of
/// `audit.db`, available here because the record crate is a regular dependency.
fn record_lines(console: &Console, stem: &str) -> Vec<Value> {
    let path = console.inner.data.join(format!("{stem}.db"));
    if !path.exists() {
        return Vec::new();
    }
    let record =
        summrise_record::Record::open_file(&path, u64::MAX).expect("the console record opens");
    record
        .read_from(0)
        .expect("the record is readable")
        .iter()
        .map(|row| serde_json::from_str(&row.json).expect("a row is JSON"))
        .collect()
}

/// One MCP request, with the peer address axum's connect-info service would insert.
fn mcp_request(uri: &str, authorization: Option<&str>, peer: Option<SocketAddr>) -> Request<Body> {
    let mut builder = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json")
        .header("accept", "application/json");
    if let Some(value) = authorization {
        builder = builder.header("authorization", value);
    }
    let mut request = builder
        .body(Body::from(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#))
        .expect("the request builds");
    if let Some(peer) = peer {
        request.extensions_mut().insert(ConnectInfo(peer));
    }
    request
}

/// The peer address a test request comes from.
fn peer() -> SocketAddr {
    SocketAddr::from(([203, 0, 113, 7], 40_000))
}

/// **A REFUSED BEARER IS ATTRIBUTABLE AND NEVER STORED.**
///
/// The denial row carries a truncated hash of the presented value, its length class, the
/// route and the peer, so an operator can match a stale client against the token store. It
/// carries neither the value nor a prefix of it: the hash is one-way and the length is a
/// class, so the line cannot be replayed as the credential.
#[tokio::test]
async fn a_refused_bearer_is_fingerprinted_without_storing_it() {
    let console = real_console();
    let presented = format!("srm_{}", "11".repeat(32));
    let response = console
        .router()
        .oneshot(mcp_request(
            "/mcp/all",
            Some(&format!("Bearer {presented}")),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let denials = record_lines(&console, "denials");
    let line = denials.last().expect("the refusal is a denial line");
    assert_eq!(line["kind"], json!("denied"));
    assert_eq!(line["status"], json!(401));
    assert_eq!(line["detail"], json!("unknown_api_token"));
    let expected = &crate::tokens::hash_token(&presented)[..8];
    assert_eq!(line["credential_fp"], json!(expected));
    assert_eq!(line["credential_len"], json!("64-127"));
    assert_eq!(line["route"], json!("/mcp/all"));
    assert_eq!(line["source"], json!("203.0.113.7"));
    let text = line.to_string();
    assert!(
        !text.contains(&presented),
        "the token is never stored: {line}"
    );
    assert!(
        !text.contains(&presented[4..12]),
        "not even a token prefix beyond the public `srm_` convention: {line}"
    );
    assert!(
        line["detail"].as_str().expect("a detail").len() <= 200,
        "the detail stays bounded: {line}"
    );
}

/// The per-device door names its own route template, not the caller's path segment.
#[tokio::test]
async fn a_refused_bearer_on_a_device_door_names_that_route() {
    let console = real_console();
    let presented = format!("srm_{}", "22".repeat(32));
    let response = console
        .router()
        .oneshot(mcp_request(
            &format!("/mcp/{}", "ab".repeat(32)),
            Some(&format!("Bearer {presented}")),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let denials = record_lines(&console, "denials");
    let line = denials.last().expect("the refusal is a denial line");
    assert_eq!(line["route"], json!("/mcp/:id"));
    assert_eq!(
        line["credential_fp"],
        json!(&crate::tokens::hash_token(&presented)[..8])
    );
    assert!(
        line.get("source").is_none(),
        "no peer is recorded when axum gave none: {line}"
    );
}

/// A refusal with no credential still names where it came from: the route and the peer are
/// the only attribution there is, and neither is caller-chosen.
#[tokio::test]
async fn a_refusal_without_a_bearer_still_names_the_route_and_source() {
    let console = real_console();
    let response = console
        .router()
        .oneshot(mcp_request("/mcp/all", None, Some(peer())))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let denials = record_lines(&console, "denials");
    let line = denials.last().expect("the refusal is a denial line");
    assert_eq!(line["route"], json!("/mcp/all"));
    assert_eq!(line["source"], json!("203.0.113.7"));
    assert!(
        line.get("credential_fp").is_none() && line.get("credential_len").is_none(),
        "there was no credential to fingerprint: {line}"
    );
}

/// The operator gate attributes a refusal on an ordinary route by its matched route, so the
/// source of the 401s that never carried a credential is not lost either. The ops gate does
/// the same for an ops path it refuses before dispatch.
#[tokio::test]
async fn an_operator_route_refusal_names_its_route_and_source() {
    let console = real_console();
    for uri in ["/tokens", "/ops/query"] {
        let mut request = Request::builder()
            .uri(uri)
            .body(Body::empty())
            .expect("the request builds");
        request.extensions_mut().insert(ConnectInfo(peer()));
        let response = console.router().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{uri}");

        let denials = record_lines(&console, "denials");
        let line = denials.last().expect("the refusal is a denial line");
        assert_eq!(line["route"], json!(uri), "{uri}");
        assert_eq!(line["source"], json!("203.0.113.7"), "{uri}");
    }
}

/// A `txn_ended` JSON-RPC error gains a structured next step and keeps its own fields.
#[test]
fn a_txn_ended_error_names_the_next_call() {
    let mut reply = Reply::Error(json!({
        "jsonrpc": "2.0",
        "id": 7,
        "error": {
            "code": -32000,
            "message": "runs.exec: txn_ended: that transaction has ended; begin a new one",
        },
    }));
    add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
    let Reply::Error(error) = reply else {
        panic!("the reply stays an error");
    };
    assert_eq!(error["id"], json!(7));
    assert_eq!(error["error"]["data"]["next"]["action"], json!("begin_txn"));
    assert_eq!(error["error"]["data"]["next"]["tool"], json!("txn.begin"));
    assert_eq!(error["error"]["data"]["next"]["reason"], json!("txn_ended"));
}

/// A tool-level `txn_ended` refusal gets the same data under `structuredContent`, merged.
#[test]
fn a_txn_ended_tool_refusal_merges_the_next_hint() {
    let mut reply = Reply::Result(json!({
        "content": [{ "type": "text", "text": "runs.exec: txn_ended: begin a new one" }],
        "isError": true,
        "structuredContent": { "txn": "txn-1" },
    }));
    add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
    let Reply::Result(result) = reply else {
        panic!("the reply stays a result");
    };
    assert_eq!(result["structuredContent"]["txn"], json!("txn-1"));
    assert_eq!(
        result["structuredContent"]["next"]["action"],
        json!("begin_txn")
    );
}

/// A `session_required` JSON-RPC error names the session step, bounded like every hint.
#[test]
fn a_session_required_error_names_the_session_step() {
    let mut reply = Reply::Error(json!({
        "jsonrpc": "2.0",
        "id": 3,
        "error": {
            "code": -32000,
            "message": "files.write: session_required: this call must ride a session",
        },
    }));
    add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
    let Reply::Error(error) = reply else {
        panic!("the reply stays an error");
    };
    assert_eq!(error["id"], json!(3));
    let next = &error["error"]["data"]["next"];
    assert_eq!(next["action"], json!("create_session"));
    assert_eq!(next["tool"], json!("terminal.create"));
    assert_eq!(next["reason"], json!("session_required"));
    let hint = next["hint"].as_str().expect("a hint");
    assert!(!hint.is_empty());
    assert!(
        hint.chars().count() <= crate::mcp::NEXT_HINT_MAX_CHARS,
        "the hint stays bounded: {hint}"
    );
}

/// A tool-level `session_required` refusal merges its hint into structuredContent.
#[test]
fn a_session_required_tool_refusal_merges_the_next_hint() {
    let mut reply = Reply::Result(json!({
        "content": [{ "type": "text", "text": "txn.begin: session_required: create one" }],
        "isError": true,
        "structuredContent": { "hint": "the device's own field" },
    }));
    add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
    let Reply::Result(result) = reply else {
        panic!("the reply stays a result");
    };
    assert_eq!(
        result["structuredContent"]["hint"],
        json!("the device's own field"),
        "a device field is never overwritten"
    );
    assert_eq!(
        result["structuredContent"]["next"]["action"],
        json!("create_session")
    );
}

/// The full machine id the refusal came from: the value a caller passes as `device`.
const REFUSING_DEVICE: &str = "4c718d6e44c83388c7e07bd0d811fa0b7cf22e2fced85d35d0021dd26b11f687";

/// The top denial must hand the caller the exact recovery call: which tool, on which device,
/// with which arguments, rather than an English instruction the agent has to reconstruct.
#[test]
fn a_session_required_hint_carries_the_exact_next_call_on_the_refusing_device() {
    let mut reply = Reply::Error(json!({
        "jsonrpc": "2.0",
        "id": 9,
        "error": {
            "code": -32000,
            "message": "files.list: session_required: this call must ride a session",
        },
    }));
    add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
    let Reply::Error(error) = reply else {
        panic!("the reply stays an error");
    };
    assert_eq!(
        error["error"]["message"],
        json!("files.list: session_required: this call must ride a session"),
        "the hint is additive; the device's refusal is untouched"
    );
    let next = &error["error"]["data"]["next"];
    assert_eq!(next["action"], json!("create_session"));
    assert_eq!(next["reason"], json!("session_required"));
    assert_eq!(next["call"]["tool"], json!("terminal.create"));
    assert_eq!(next["call"]["device"], json!(REFUSING_DEVICE));
    assert_eq!(next["call"]["arguments"]["kind"], json!("pty"));
    let hint = next["hint"].as_str().expect("a hint");
    assert!(
        hint.contains("terminal.create"),
        "the prose names the next tool: {hint}"
    );
    assert!(
        hint.chars().count() <= crate::mcp::NEXT_HINT_MAX_CHARS,
        "the hint stays bounded: {hint}"
    );
}

/// A tool-level `session_required` refusal carries the same exact call under structuredContent.
#[test]
fn a_session_required_tool_refusal_carries_the_exact_next_call() {
    let mut reply = Reply::Result(json!({
        "content": [{ "type": "text", "text": "host.facts: session_required: create one" }],
        "isError": true,
    }));
    add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
    let Reply::Result(result) = reply else {
        panic!("the reply stays a result");
    };
    let next = &result["structuredContent"]["next"];
    assert_eq!(next["call"]["tool"], json!("terminal.create"));
    assert_eq!(next["call"]["device"], json!(REFUSING_DEVICE));
    assert_eq!(next["call"]["arguments"]["kind"], json!("pty"));
}

/// Every other answer is left exactly as the device sent it.
#[test]
fn a_plain_refusal_is_not_given_a_next_hint() {
    let mut error = Reply::Error(json!({
        "jsonrpc": "2.0",
        "id": 1,
        "error": { "code": -32000, "message": "runs.exec: txn_required: begin a transaction" },
    }));
    add_refusal_next_hint(&mut error, REFUSING_DEVICE);
    let Reply::Error(error) = error else {
        panic!("the reply stays an error");
    };
    assert!(
        error["error"].get("data").is_none(),
        "a refusal with no next step is unchanged: {error}"
    );

    let mut result = Reply::Result(json!({
        "content": [{ "type": "text", "text": "ok" }],
        "isError": false,
    }));
    add_refusal_next_hint(&mut result, REFUSING_DEVICE);
    let Reply::Result(result) = result else {
        panic!("the reply stays a result");
    };
    assert!(
        result.get("structuredContent").is_none(),
        "a success answer is unchanged: {result}"
    );
}

/// An ambiguous device argument names the machine id as the next step; a scope refusal does not.
#[test]
fn an_ambiguous_device_refusal_carries_the_machine_id_step() {
    let (message, data) = device_resolution_refusal("SAME", &DeviceResolution::Ambiguous);
    assert!(message.contains("ambiguous"), "{message}");
    assert_eq!(data["device"], json!("SAME"));
    assert_eq!(data["next"]["action"], json!("use_machine_id"));
    assert!(
        data["next"]["hint"]
            .as_str()
            .expect("a hint")
            .chars()
            .count()
            <= crate::mcp::NEXT_HINT_MAX_CHARS
    );

    let candidates = vec![
        DeviceRef {
            id: "a".to_owned(),
            name: None,
        },
        DeviceRef {
            id: "b".to_owned(),
            name: None,
        },
    ];
    let (message, data) =
        device_resolution_refusal("files", &DeviceResolution::AmbiguousService(candidates));
    assert!(message.contains("ambiguous"), "{message}");
    assert_eq!(data["next"]["action"], json!("use_machine_id"));

    // The scope refusal keeps its answer: same sentence shape, data with only the device.
    let (message, data) = device_resolution_refusal("elsewhere", &DeviceResolution::OutOfScope);
    assert!(message.contains("not permitted"), "{message}");
    assert_eq!(data, json!({ "device": "elsewhere" }));
}

/// A bare `runs.exec` is the one-shot's case; every explicit value keeps the old path.
#[test]
fn a_bare_runs_exec_is_the_only_one_shot() {
    let call = |tool: &str, arguments: Value| {
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": tool, "arguments": arguments },
        })
    };
    assert!(bare_runs_exec(&call(
        "runs.exec",
        json!({ "command": "hostname" })
    )));
    assert!(!bare_runs_exec(&call(
        "runs.exec",
        json!({ "command": "hostname", "txn": "txn-1" })
    )));
    assert!(!bare_runs_exec(&call(
        "runs.exec",
        json!({ "command": "hostname", "session": "session-1" })
    )));
    assert!(!bare_runs_exec(&call(
        "files.write",
        json!({ "path": "x", "content": "y" })
    )));
    // An empty txn is absent, the same rule tag_request applies.
    assert!(bare_runs_exec(&call(
        "runs.exec",
        json!({ "command": "hostname", "txn": "" })
    )));
}

/// The one-shot's ids join the run's own facts in the result the caller reads back.
#[test]
fn a_one_shot_result_carries_its_ids() {
    let one = OneShot {
        session: "session-1".to_owned(),
        txn: "txn-1".to_owned(),
    };
    let run = json!({ "id": "run-1", "exit_code": 0 });
    let mut reply = Reply::Result(json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": {
            "content": [{ "type": "text", "text": run.to_string() }],
            "isError": false,
            "structuredContent": run,
        }
    }));
    attach_one_shot_ids(&mut reply, &one);
    let Reply::Result(response) = reply else {
        panic!("a result")
    };
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .expect("the run's text");
    let body: Value = serde_json::from_str(text).expect("the run's JSON");
    assert_eq!(body["txn"], json!("txn-1"));
    assert_eq!(body["session"], json!("session-1"));
    assert_eq!(body["auto"], json!(true));
    assert_eq!(body["exit_code"], json!(0), "the run's own facts are kept");
    assert_eq!(
        response["result"]["structuredContent"]["txn"],
        json!("txn-1")
    );
}

// ---- C4-4: one bump path, acknowledged delivery ----

/// One console with a live control-capable device channel, an admin bearer and a member to
/// revoke. Every bump site starts from a fresh one.
async fn bump_site_console() -> (
    Console,
    String,
    crate::channels::TestChannel,
    HeaderValue,
    PrincipalId,
) {
    let mut console = real_console();
    Arc::get_mut(&mut console.inner)
        .expect("the test owns the console")
        .p3_principals = true;
    let key = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
    let device_id = hex::encode(&key.verifying_key().to_bytes());
    lock(&console.inner.devices)
        .register(&device_id, &device_id, None, &[3u8; 32], 1_000)
        .expect("the test device registers");
    console
        .inner
        .channels
        .admit_for(&device_id, &console.inner.workspace_id());
    console.inner.channels.announce_control_state(&device_id, 1);
    let channel = console.inner.channels.open_for_test(&device_id).await;
    let bearer = session_bearer(&console).await;
    let target = PrincipalId::from_hex(&"cd".repeat(16)).expect("a principal id");
    assert!(
        lock(&console.inner.workspace)
            .join_member(
                crate::workspace::Member {
                    principal: target,
                    role: Role::Member,
                    joined_at_ms: 1_000,
                    label: None,
                },
                &console.inner.data,
            )
            .is_ok(),
        "the member joins"
    );
    (console, device_id, channel, bearer, target)
}

/// Every epoch bump reaches the connected device: the bump and the broadcast are one act.
#[tokio::test]
async fn every_bump_site_broadcasts_the_new_epoch() {
    #[derive(Clone, Copy, Debug)]
    enum Bump {
        DeviceRemoved,
        MemberRoleChanged,
        MemberRemoved,
    }

    for bump in [
        Bump::DeviceRemoved,
        Bump::MemberRoleChanged,
        Bump::MemberRemoved,
    ] {
        let (console, device_id, mut channel, bearer, target) = bump_site_console().await;
        let router = console.router();
        let before = lock(&console.inner.workspace).grant_epoch;
        let request = match bump {
            Bump::DeviceRemoved => Request::builder()
                .method("DELETE")
                .uri(format!("/fleet/{device_id}"))
                .header(header::AUTHORIZATION, bearer.clone())
                .body(Body::empty())
                .expect("a request"),
            Bump::MemberRoleChanged => Request::builder()
                .method("POST")
                .uri(format!("/members/{}/role", target.as_hex()))
                .header(header::AUTHORIZATION, bearer.clone())
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "role": "operator" }).to_string()))
                .expect("a request"),
            Bump::MemberRemoved => Request::builder()
                .method("POST")
                .uri(format!("/members/{}/remove", target.as_hex()))
                .header(header::AUTHORIZATION, bearer.clone())
                .body(Body::empty())
                .expect("a request"),
        };
        let response = router.oneshot(request).await.expect("the router answers");
        assert!(
            response.status().is_success(),
            "{bump:?}: {}",
            response.status()
        );

        let frame = tokio::time::timeout(Duration::from_secs(2), channel.next_control_frame())
            .await
            .unwrap_or_else(|_| panic!("{bump:?} wrote no control frame"));
        assert_eq!(
            frame["control"]["grant_epoch"].as_u64(),
            Some(before + 1),
            "{bump:?}: the frame carries the new epoch"
        );
    }
}

// ---- R48: a grant the target device can actually verify ----

/// One real `POST /grants`; `capability` announces the device's pin before the call.
async fn grant_for(
    console: &Console,
    device_id: &str,
    bearer: &HeaderValue,
    capability: bool,
) -> crate::grants::GrantEnvelope {
    if capability {
        console.inner.channels.announce_control_state(device_id, 1);
    }
    let request = Request::builder()
        .method("POST")
        .uri("/grants")
        .header(header::AUTHORIZATION, bearer.clone())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "device_id": device_id, "tools": ["files.read"], "expires_in_s": 60 })
                .to_string(),
        ))
        .expect("a request");
    let response = console
        .router()
        .oneshot(request)
        .await
        .expect("the router answers");
    assert_eq!(response.status(), StatusCode::OK, "the grant is issued");
    let bytes = axum::body::to_bytes(response.into_body(), 1024)
        .await
        .expect("the answer is readable");
    serde_json::from_slice(&bytes).expect("a grant envelope")
}

/// A device that never advertised the pin gets a legacy grant a 2.0.47 verifier accepts;
/// one that did advertise it keeps the epoch-bearing form — no downgrade. Neither path
/// adds an authorization step or writes a second audit row.
#[tokio::test]
async fn an_old_device_gets_a_verifiable_legacy_grant_and_a_new_one_keeps_its_epoch() {
    let console = real_console();
    let key = ed25519_dalek::SigningKey::from_bytes(&[0x22; 32]);
    let device_id = hex::encode(&key.verifying_key().to_bytes());
    lock(&console.inner.devices)
        .register(&device_id, &device_id, None, &[3u8; 32], 1_000)
        .expect("the device registers");
    let bearer = session_bearer(&console).await;
    let workspace_epoch = lock(&console.inner.workspace).grant_epoch;
    assert!(workspace_epoch >= 1, "a workspace opens with an epoch");
    let verifying = console.inner.grant_key.verifying_key();

    // No status frame yet: the console has no pin capability for this device.
    let before = console.inner.audit.newest(50).await.len();
    let legacy = grant_for(&console, &device_id, &bearer, false).await;
    assert_eq!(
        legacy.grant.grant_epoch, 0,
        "no advertised pin means no epoch claim"
    );
    let canonical = crate::grants::canonical_2047(&legacy.grant);
    assert_eq!(
        summrise_core::grant::canonical_message(&legacy.grant),
        canonical,
        "the legacy message has no sixth line"
    );
    let bytes = hex::decode_64(&legacy.signature).expect("a 64-byte signature");
    verifying
        .verify_strict(
            canonical.as_bytes(),
            &ed25519_dalek::Signature::from_bytes(&bytes),
        )
        .expect("the 2.0.47 device can verify the legacy grant");
    let rows = console.inner.audit.newest(50).await;
    assert_eq!(
        rows.len(),
        before + 1,
        "one POST writes exactly one audit row"
    );
    assert_eq!(rows[0]["detail"], json!("allow_destructive=false"));

    // The device then advertises the pin: the same handler signs the epoch-bearing form.
    let epoch = grant_for(&console, &device_id, &bearer, true).await;
    assert_eq!(
        epoch.grant.grant_epoch, workspace_epoch,
        "an advertised pin is not downgraded"
    );
    let canonical = summrise_core::grant::canonical_message(&epoch.grant);
    assert_ne!(
        canonical,
        crate::grants::canonical_2047(&epoch.grant),
        "the new device gets the sixth line"
    );
    let bytes = hex::decode_64(&epoch.signature).expect("a 64-byte signature");
    verifying
        .verify_strict(
            canonical.as_bytes(),
            &ed25519_dalek::Signature::from_bytes(&bytes),
        )
        .expect("a new device verifies the epoch grant");
}

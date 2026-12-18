//! The mesh grant and authorization tests.
//!
//! A pure move from `mesh/tests.rs`. The assertions are unchanged; the shared
//! fixtures stay in the parent test module and are reached through [`super`].

use super::*;

#[tokio::test]
async fn a_build_with_no_pinned_console_key_serves_no_mesh() {
    // The placeholder build is the one CI compiles. It must refuse to arm a link whose frames
    // it could not verify; a build that pins a key skips this test's premise.
    if crate::build_pin::pinned_console_key().is_ok() {
        return;
    }
    let broker = start_broker().await;
    let target = device("mesh-no-key", &broker, None);

    let slot = DialSlot::new();
    let reader = slot.clone();
    let handle = spawn(target.link.clone(), target.server.clone(), slot);
    let _ = timeout(Duration::from_secs(1), handle)
        .await
        .expect("a placeholder build starts no link and never retries one");
    let (generation, dial_handle) = reader.snapshot();
    assert_eq!(
        generation, 0,
        "a disabled mesh build publishes no generation into its slot"
    );
    assert!(
        dial_handle.is_none(),
        "a disabled mesh build holds no dial handle in its slot"
    );
}

#[tokio::test]
async fn a_granted_state_get_over_the_mesh_answers_the_device_document() {
    let mut pair = pair("mesh-granted").await;
    let caller = pair._dialer.peer_id();
    let grant = grant_for(&pair.target.peer_id(), &["state.get"], now_ms() + 60_000);

    let reply = pair.ask(state_call(101), Some(grant)).await;

    assert_eq!(reply["id"], 7, "the payload id is echoed: {reply}");
    assert_eq!(reply["result"]["id"], 101, "{reply}");
    assert!(
        reply["result"]["result"]["isError"] != true,
        "the granted read succeeds: {reply}"
    );
    let document: Value = serde_json::from_str(
        reply["result"]["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("state.get answers text: {reply}")),
    )
    .expect("state.get answers one JSON document");
    assert_eq!(
        document["state"]["install"]["dir"],
        pair.target.config.install.display().to_string(),
        "the peer reads the same document /api/state answers: {document}"
    );
    assert_eq!(document["health"]["status"], "ok", "{document}");

    let lines = audit_lines(&pair.target.config);
    assert_eq!(lines.len(), 2, "one call is a begin and an end: {lines:?}");
    assert_eq!(lines[0]["event"], "begin");
    assert_eq!(lines[0]["tool"], "state.get");
    assert_eq!(lines[0]["decision"], "allow");
    assert_eq!(
        lines[0]["transport"], "mesh",
        "a mesh call is not a loopback one: {lines:?}"
    );
    assert_eq!(
        lines[0]["peer"], caller,
        "the begin line names the channel's pinned public key: {lines:?}"
    );
    assert_eq!(lines[1]["event"], "end");
    assert_eq!(lines[1]["ok"], true);
    assert_eq!(lines[1]["transport"], "mesh");
    assert_eq!(
        lines[1]["peer"], caller,
        "the end line names the same caller as its begin: {lines:?}"
    );
}

#[tokio::test]
async fn a_mesh_frame_trace_reaches_the_callee_audit_row() {
    let mut pair = pair("mesh-trace").await;
    let grant = grant_for(&pair.target.peer_id(), &["state.get"], now_ms() + 60_000);
    // The entry's request id: the join key between its ingress row and this device's pair.
    let trace = "0123456789abcdef0123456789abcdef";

    let reply = pair
        .exchange(json!({
            "id": 7,
            "mcp": state_call(201),
            "grant": grant,
            "trace": trace,
        }))
        .await;

    assert!(
        reply["result"]["result"]["isError"] != true,
        "the granted read runs: {reply}"
    );
    let lines = audit_lines(&pair.target.config);
    let call_lines: Vec<&Value> = lines
        .iter()
        .filter(|line| line["kind"] != "mcp_stage")
        .collect();
    assert_eq!(
        call_lines.len(),
        2,
        "one call is a begin and an end: {lines:?}"
    );
    assert_eq!(
        call_lines[0]["call"], trace,
        "the begin row carries the frame's trace, not one this device minted: {lines:?}"
    );
    // The target also records its execute stage under the same trace (O10), so a slow or
    // cancelled call can be read without guessing which layer held it.
    let stage = lines
        .iter()
        .find(|line| line["kind"] == "mcp_stage")
        .unwrap_or_else(|| {
            panic!("the target records an execute stage for a traced call: {lines:?}")
        });
    assert_eq!(stage["trace"], trace);
    assert_eq!(stage["side"], "target");
    assert_eq!(stage["tool"], "state.get");
    assert_eq!(stage["may_have_run"], true);
    assert_eq!(stage["status"], 200);
    assert!(stage["admission_ms"].as_u64().is_some());
    assert!(stage["execute_ms"].as_u64().is_some());
    assert!(stage["encode_ms"].as_u64().is_some());
}

#[tokio::test]
async fn a_mesh_frame_with_no_grant_is_refused_and_audited_deny() {
    let mut pair = pair("mesh-no-grant").await;
    let caller = pair._dialer.peer_id();

    let reply = pair.ask(state_call(102), None).await;

    assert_eq!(reply["id"], 7);
    assert_eq!(
        reply["error"]["error"]["code"], -32001,
        "a frame with no grant is refused before it runs: {reply}"
    );
    assert!(
        reply["error"]["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("no console grant")),
        "{reply}"
    );
    let lines = audit_lines(&pair.target.config);
    assert_eq!(lines[0]["decision"], "deny");
    assert_eq!(lines[0]["tool"], "state.get");
    assert_eq!(lines[0]["transport"], "mesh");
    assert_eq!(
        lines[0]["peer"], caller,
        "a refused mesh call still names the peer that sent it: {lines:?}"
    );
    assert_eq!(lines[1]["ok"], false);
    assert_eq!(lines[1]["error_kind"], "no_grant");
    assert_eq!(
        lines[1]["peer"], caller,
        "the refusal's end line names the same peer: {lines:?}"
    );
}

/// A token scope has no signature: the console's authenticated channel is the only thing that
/// can stand behind one. A mesh peer is authenticated as a peer, not as the console, so a scope
/// it writes for itself must never be admitted — that would let any peer run any tool here,
/// destructive ones included, with `scopes: ["*"]` and `allow_destructive: true`.
#[tokio::test]
async fn a_mesh_peer_cannot_authorize_itself_with_a_token_scope() {
    let mut pair = pair("mesh-token-scope").await;
    let caller = pair._dialer.peer_id();

    let payload = json!({
        "id": 7,
        "token": {
            "token_id": "made-up",
            "device_id": pair.target.peer_id(),
            "scopes": ["*"],
            "allow_destructive": true,
            "expires_at_ms": null,
        },
        "mcp": state_call(104),
    });
    let reply = pair.exchange(payload).await;

    assert_eq!(
        reply["error"]["error"]["code"], -32001,
        "a self-written scope is a refusal, not a call: {reply}"
    );
    let lines = audit_lines(&pair.target.config);
    assert_eq!(lines[0]["decision"], "deny", "{lines:?}");
    assert_eq!(lines[0]["transport"], "mesh");
    assert_eq!(lines[0]["peer"], caller);
    assert_eq!(lines[1]["ok"], false);
    assert_eq!(lines[1]["error_kind"], "no_grant");
}

#[tokio::test]
async fn a_mesh_grant_signed_by_another_key_is_refused_and_audited_deny() {
    let mut pair = pair("mesh-foreign-key").await;
    let other = SigningKey::from_bytes(&[0x77; 32]);
    let grant = signed_by(
        &other,
        Grant {
            device_id: pair.target.peer_id(),
            tools: vec!["state.get".to_owned()],
            expires_at_ms: now_ms() + 60_000,
            allow_destructive: false,
            nonce: String::new(),
            grant_epoch: 0,
        },
    );

    let reply = pair.ask(state_call(103), Some(grant)).await;

    assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
    assert!(
        reply["error"]["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("signature")),
        "the refusal names the signature: {reply}"
    );
    let lines = audit_lines(&pair.target.config);
    assert_eq!(lines[0]["decision"], "deny");
    assert_eq!(lines[0]["transport"], "mesh");
    assert_eq!(lines[1]["error_kind"], "bad_grant");
}

#[tokio::test]
async fn a_mesh_expired_grant_is_refused_and_audited_deny() {
    let mut pair = pair("mesh-expired").await;
    let grant = grant_for(
        &pair.target.peer_id(),
        &["state.get"],
        (now_ms() - 600_000) as u64,
    );

    let reply = pair.ask(state_call(104), Some(grant)).await;

    assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
    assert!(
        reply["error"]["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("expired")),
        "{reply}"
    );
    let lines = audit_lines(&pair.target.config);
    assert_eq!(lines[0]["decision"], "deny");
    assert_eq!(lines[0]["transport"], "mesh");
    assert_eq!(lines[1]["error_kind"], "grant_expired");
}

#[tokio::test]
async fn a_mesh_tool_outside_the_grant_never_reaches_the_capability() {
    let mut pair = pair("mesh-outside").await;
    let grant = grant_for(&pair.target.peer_id(), &["files.read"], now_ms() + 60_000);

    let reply = pair.ask(write_call(105, "denied.txt"), Some(grant)).await;

    assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
    assert!(
        !pair.target.config.files_root.join("denied.txt").exists(),
        "a tool outside the grant must not reach the capability"
    );
    let lines = audit_lines(&pair.target.config);
    assert_eq!(lines[0]["decision"], "deny");
    assert_eq!(lines[0]["tool"], "files.write");
    assert_eq!(lines[0]["transport"], "mesh");
    assert_eq!(lines[1]["error_kind"], "tool_not_covered");
}

/// **A MESH PEER IS A CLIENT CREDENTIAL, SO ITS WORK IS SESSION-BOUND (round 27).** Without a
/// transaction the gate refuses before the capability can read anything — and the fix it names
/// is the client's: create a session, begin inside it, pass `txn` on a call that names none.
#[tokio::test]
async fn a_mesh_required_call_without_a_transaction_is_refused_before_the_capability() {
    let mut pair = pair("mesh-txn-required").await;
    let grant = grant_for(&pair.target.peer_id(), &["plugins.logs"], now_ms() + 60_000);

    let reply = pair
        .ask(
            json!({
                "jsonrpc": "2.0",
                "id": 107,
                "method": "tools/call",
                "params": { "name": "plugins.logs", "arguments": { "namespace": "hello" } },
            }),
            Some(grant),
        )
        .await;

    assert_eq!(reply["result"]["result"]["isError"], true, "{reply}");
    let sentence = reply["result"]["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    for fix in [
        "session_required",
        "terminal.create",
        "txn.begin {session, purpose}",
    ] {
        assert!(
            sentence.contains(fix),
            "the mesh refusal names {fix:?}: {sentence}"
        );
    }
    assert!(
        !sentence.contains("txn.begin {purpose}"),
        "a peer is not offered the machine's form: {sentence}"
    );
    let lines = audit_lines(&pair.target.config);
    assert_eq!(lines[0]["decision"], "deny", "{lines:?}");
    assert_eq!(lines[0]["tool"], "plugins.logs");
    assert!(
        lines[0]["txn"].is_null(),
        "no transaction was resolved: {lines:?}"
    );
    assert_eq!(lines[1]["error_kind"], "session_required", "{lines:?}");
}

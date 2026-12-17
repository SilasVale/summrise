//! Group control RPC over the mesh (slice 2b).
//!
//! The host is a process-level hook installed by `http::serve`; these tests prove the wire
//! contract `handle_channel` owns: a member's group frame is answered by the host with the
//! mesh-authenticated peer id, a stranger is refused by the host, a malformed or mixed frame is
//! a closed group error, and no group frame ever reaches `remote::admit` or the MCP server (so
//! it writes no MCP refusal/ingress row). MCP frames are unchanged: an ungranted MCP frame is
//! still refused and audited. A device with no installed host answers `group_disabled`.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use summrise_mesh::{Frame, Kind};

use super::*;
use crate::mesh::{
    clear_group_host, group_local_call, install_group_host_bridge, GroupHostBridge, GroupHostFuture,
    GROUP_DISABLED,
};
use crate::group::codes::{INVALID_REQUEST, NOT_A_MEMBER, UNKNOWN_OP};

/// A test host: the membership table and role gates are the group core's business, so this
/// fixture only proves the transport hands the host the *authenticated* peer id and leaves the
/// admission path untouched.
struct TestGroupHost {
    members: Vec<String>,
    seen: Mutex<Vec<String>>,
    local_calls: AtomicU32,
}

impl TestGroupHost {
    fn new(members: Vec<String>) -> Self {
        TestGroupHost {
            members,
            seen: Mutex::new(Vec::new()),
            local_calls: AtomicU32::new(0),
        }
    }
}

impl GroupHostBridge for TestGroupHost {
    fn group_rpc<'a>(&'a self, peer_id: &'a str, request: &'a Value) -> GroupHostFuture<'a> {
        Box::pin(async move {
            self.seen
                .lock()
                .expect("the seen-peer log")
                .push(peer_id.to_owned());
            let failure = |op: &str, id: u64, code: &str, message: &str| {
                json!({
                    "group": {"ok": false, "op": op, "id": id, "error": {"code": code, "message": message}}
                })
            };
            // The same envelope rules the group core's `parse_request` owns.
            let Some(group) = request.get("group").and_then(Value::as_object) else {
                return failure("", 0, INVALID_REQUEST, "the group member must be an object");
            };
            let op = group.get("op").and_then(Value::as_str).unwrap_or("");
            let id = match group.get("id") {
                None => 0,
                Some(value) => match value.as_u64() {
                    Some(id) => id,
                    None => {
                        return failure(
                            op,
                            0,
                            INVALID_REQUEST,
                            "`id` must be an unsigned integer",
                        )
                    }
                },
            };
            if op.trim().is_empty() {
                return failure(op, id, INVALID_REQUEST, "`op` must be a non-empty string");
            }
            if group
                .get("params")
                .is_some_and(|params| !params.is_object())
            {
                return failure(op, id, INVALID_REQUEST, "`params` must be an object");
            }
            if !self.members.iter().any(|member| member == peer_id) {
                return failure(
                    op,
                    id,
                    NOT_A_MEMBER,
                    "the authenticated peer is not a member",
                );
            }
            match op {
                "status" => json!({
                    "group": {
                        "ok": true,
                        "op": op,
                        "id": id,
                        "result": {"role": "admin", "saw_peer": peer_id},
                    }
                }),
                _ => failure(op, id, UNKNOWN_OP, "unknown group op"),
            }
        })
    }

    fn group_local_admin<'a>(&'a self, request: &'a Value) -> GroupHostFuture<'a> {
        Box::pin(async move {
            self.local_calls.fetch_add(1, Ordering::SeqCst);
            let op = request["group"]["op"].as_str().unwrap_or("");
            let id = request["group"]["id"].as_u64().unwrap_or(0);
            json!({
                "group": {
                    "ok": true,
                    "op": op,
                    "id": id,
                    "result": {"role": "admin", "local": true},
                }
            })
        })
    }
}

/// The whole group-frame path in one test: the hook is process-level, so the member, stranger,
/// malformed, MCP-unchanged and host-off cases run in sequence rather than racing each other.
#[tokio::test]
async fn group_frames_are_answered_by_the_host_and_never_reach_mcp_admission() {
    // The group host hook is process-level: this test installs/clears it, so it serializes with
    // the hub-attach test that installs the real host (both take the node epoch test lock).
    let _guard = crate::node::EPOCH_TEST_LOCK
        .lock()
        .expect("the group hook test");
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (dialer, target) = ordered(
        device("group-member", &broker, Some(relay)),
        device("group-host", &broker, Some(relay)),
    );
    let member = dialer.peer_id();
    let host = Arc::new(TestGroupHost::new(vec![member.clone()]));
    install_group_host_bridge(host.clone());

    let (session, channel, serving) = connect(&dialer, &target).await;
    let mut pair = Pair {
        target,
        _session: session,
        channel,
        _dialer: dialer,
        _serving: serving,
    };

    // 1. The local-admin entry is in-process: no mesh dial, no peer id in the request.
    let local = group_local_call(&json!({"group": {"op": "status", "params": {}, "id": 5}}))
        .await
        .expect("an installed host answers the local-admin entry");
    assert_eq!(local["group"]["ok"], true, "{local}");
    assert_eq!(local["group"]["op"], "status", "{local}");
    assert_eq!(local["group"]["id"], 5, "{local}");
    assert_eq!(local["group"]["result"]["role"], "admin", "{local}");
    assert_eq!(local["group"]["result"]["local"], true, "{local}");
    assert_eq!(host.local_calls.load(Ordering::SeqCst), 1);

    // 2. A member group frame is answered by the host with the authenticated peer id, and the
    //    group namespace writes no MCP refusal or ingress row.
    let before = audit_lines(&pair.target.config).len();
    let reply = pair
        .exchange(json!({"group": {"op": "status", "params": {}, "id": 41}}))
        .await;
    assert_eq!(reply["group"]["ok"], true, "{reply}");
    assert_eq!(reply["group"]["op"], "status", "{reply}");
    assert_eq!(reply["group"]["id"], 41, "{reply}");
    assert_eq!(
        reply["group"]["result"]["saw_peer"], member.as_str(),
        "the host sees the channel's authenticated peer: {reply}"
    );
    assert_eq!(reply["group"]["result"]["role"], "admin", "{reply}");
    assert!(
        audit_lines(&pair.target.config).len() == before,
        "a group frame writes no MCP refusal/ingress row"
    );

    // 3. Malformed or mixed group frames are closed group errors, never MCP admission. A mixed
    //    frame (group + mcp/grant) is refused by the mesh layer before the host runs; a
    //    malformed envelope reaches the host, which answers `invalid_request` like the group core.
    let mixed = [
        json!({
            "group": {"op": "status", "params": {}, "id": 42},
            "mcp": {"jsonrpc": "2.0", "id": 1, "method": "tools/list"},
        }),
        json!({
            "group": {"op": "status", "params": {}, "id": 42},
            "grant": {"grant": {}},
        }),
    ];
    for payload in mixed {
        let seen_before = host.seen.lock().expect("seen").len();
        let reply = pair.exchange(payload.clone()).await;
        assert_eq!(reply["group"]["ok"], false, "{payload} -> {reply}");
        assert_eq!(
            reply["group"]["error"]["code"], INVALID_REQUEST,
            "{payload} -> {reply}"
        );
        assert!(
            audit_lines(&pair.target.config).len() == before,
            "a mixed group frame writes no MCP refusal/ingress row: {payload}"
        );
        assert_eq!(
            host.seen.lock().expect("seen").len(),
            seen_before,
            "a mixed frame is refused before the host runs: {payload}"
        );
    }
    for payload in [
        json!({"group": "not-an-object"}),
        json!({"group": {"op": "status", "params": {}, "id": "not-a-number"}}),
        json!({"group": {"op": "status", "params": [], "id": 42}}),
    ] {
        let reply = pair.exchange(payload.clone()).await;
        assert_eq!(reply["group"]["ok"], false, "{payload} -> {reply}");
        assert_eq!(
            reply["group"]["error"]["code"], INVALID_REQUEST,
            "{payload} -> {reply}"
        );
        assert!(
            audit_lines(&pair.target.config).len() == before,
            "a malformed group frame writes no MCP refusal/ingress row: {payload}"
        );
    }

    // 4. A stranger completes the pinned transport, but the host decides by the authenticated
    //    peer id: a member id claimed inside params cannot borrow membership.
    let stranger = device("group-stranger", &broker, Some(relay));
    let mut stranger_session = stranger.link.join().await.expect("the stranger joins");
    let mut stranger_channel = timeout(
        PATIENCE,
        stranger_session.connect(&pair.target.peer_id(), now_ms()),
    )
    .await
    .expect("the stranger dial times out")
    .expect("the stranger reaches the host transport");
    stranger_channel
        .send_frame(&Frame {
            kind: Kind::Req,
            id: 7,
            payload: json!({
                "group": {"op": "status", "params": {"claimed_peer": member}, "id": 7}
            }),
        })
        .await
        .expect("the stranger sends its group frame");
    let refused = timeout(PATIENCE, stranger_channel.recv_frame())
        .await
        .expect("the host answers the stranger")
        .expect("the refusal arrives");
    assert_eq!(refused.payload["group"]["ok"], false, "{:?}", refused.payload);
    assert_eq!(
        refused.payload["group"]["error"]["code"], "not_a_member",
        "{:?}",
        refused.payload
    );
    assert_eq!(
        host.seen.lock().expect("the seen-peer log").last().map(String::as_str),
        Some(stranger.peer_id().as_str()),
        "the host saw the stranger's own authenticated peer id"
    );
    assert!(
        audit_lines(&pair.target.config).len() == before,
        "the stranger's group refusal writes no MCP refusal row"
    );

    // 5. An MCP frame is unchanged: no grant is still refused through `remote::admit` and
    //    still audited. It is a separate frame, not a group one.
    let reply = pair.ask(state_call(102), None).await;
    assert_eq!(reply["id"], 7, "{reply}");
    assert_eq!(
        reply["error"]["error"]["code"], -32001,
        "an ungranted MCP frame is still refused: {reply}"
    );
    let after_mcp = audit_lines(&pair.target.config);
    assert_eq!(
        after_mcp.len(),
        before + 2,
        "the MCP refusal writes its deny/end pair: {after_mcp:?}"
    );
    assert_eq!(after_mcp[before]["decision"], "deny");
    assert_eq!(after_mcp[before]["transport"], "mesh");

    // 6. A device with no installed host serves no group frame: the closed `group_disabled`
    //    answer, no admission, no audit row. Local admin is `None`.
    clear_group_host();
    let before_disabled = audit_lines(&pair.target.config).len();
    let reply = pair
        .exchange(json!({"group": {"op": "status", "params": {}, "id": 43}}))
        .await;
    assert_eq!(reply["group"]["ok"], false, "{reply}");
    assert_eq!(reply["group"]["error"]["code"], GROUP_DISABLED, "{reply}");
    assert_eq!(reply["group"]["id"], 43, "{reply}");
    assert_eq!(
        audit_lines(&pair.target.config).len(),
        before_disabled,
        "a disabled group frame writes no MCP refusal/ingress row"
    );
    assert!(
        group_local_call(&json!({"group": {"op": "status", "params": {}, "id": 44}}))
            .await
            .is_none(),
        "no installed host means no local-admin dispatch"
    );
}

/// The control-fact auto-join learning: an admitted control-only frame records the sending
/// peer as `host_peer_id` in `<data>/group-client.json`, preserving the group client's other
/// keys; a different recorded host is never overwritten and malformed files are left untouched.
#[test]
fn an_admitted_control_fact_learns_the_group_host_peer_id() {
    use summrise_protocol::ControlStateV1;

    let _guard = crate::node::EPOCH_TEST_LOCK.lock().expect("the epoch test");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a test runtime");
    runtime.block_on(async {
        let broker = start_broker().await;
        let target = device("group-learn", &broker, None);
        let root = signing();
        let key = root.verifying_key();
        let workspace = "08".repeat(16);
        let now = now_ms();
        let hub_peer = "ab".repeat(32);
        let other_peer = "cd".repeat(32);
        let data = target.config.data.clone();
        register_mesh_data_dir(&target.peer_id(), data.clone());
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(&workspace, 1));
        let fact = |epoch: u64| {
            let mut fact =
                ControlStateV1::new(&workspace, epoch, now, &"00".repeat(64)).expect("a fact");
            fact.signature = hex(&root.sign(fact.canonical_message().as_bytes()).to_bytes());
            json!({"id": 0, "control": serde_json::to_value(&fact).expect("json")})
        };

        // The hub's control-only frame is admitted and records the peer id.
        let reply = answer(
            &target.server,
            &key,
            &target.peer_id(),
            &hub_peer,
            &fact(2),
            None,
            None,
        )
        .await;
        assert!(reply.is_none(), "a verified control-only frame gets no answer");
        let path = data.join("group-client.json");
        let body: Value =
            serde_json::from_slice(&std::fs::read(&path).expect("group-client.json is written"))
                .expect("group-client.json is JSON");
        assert_eq!(body["host_peer_id"], hub_peer.as_str(), "{body}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path)
                .expect("the file exists")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "group-client.json is owner-only");
        }

        // A later control fact from the same host is a no-op (no rewrite of the other keys).
        std::fs::write(
            &path,
            serde_json::to_vec_pretty(&json!({
                "group_name": "Local",
                "host_peer_id": hub_peer,
                "local_admin": true,
            }))
            .expect("fixture json"),
        )
        .expect("the fixture config is writable");
        let reply = answer(
            &target.server,
            &key,
            &target.peer_id(),
            &hub_peer,
            &fact(2),
            None,
            None,
        )
        .await;
        assert!(reply.is_none());
        let body: Value =
            serde_json::from_slice(&std::fs::read(&path).expect("group-client.json")).expect("json");
        assert_eq!(body["group_name"], "Local", "{body}");
        assert_eq!(body["local_admin"], true, "{body}");
        assert_eq!(body["host_peer_id"], hub_peer.as_str(), "{body}");

        // A frame from a different peer never replaces a recorded host.
        let reply = answer(
            &target.server,
            &key,
            &target.peer_id(),
            &other_peer,
            &fact(3),
            None,
            None,
        )
        .await;
        assert!(reply.is_none(), "the control fact itself is still admitted");
        let body: Value =
            serde_json::from_slice(&std::fs::read(&path).expect("group-client.json")).expect("json");
        assert_eq!(
            body["host_peer_id"], hub_peer.as_str(),
            "a different peer cannot overwrite the recorded host: {body}"
        );

        // A missing host_peer_id key is merged into an existing config, preserving its keys.
        std::fs::write(
            &path,
            serde_json::to_vec_pretty(&json!({"group_name": "Local"})).expect("fixture json"),
        )
        .expect("the fixture config is writable");
        let reply = answer(
            &target.server,
            &key,
            &target.peer_id(),
            &other_peer,
            &fact(4),
            None,
            None,
        )
        .await;
        assert!(reply.is_none());
        let body: Value =
            serde_json::from_slice(&std::fs::read(&path).expect("group-client.json")).expect("json");
        assert_eq!(body["group_name"], "Local", "{body}");
        assert_eq!(body["host_peer_id"], other_peer.as_str(), "{body}");

        // A document that is not a JSON object is never clobbered.
        std::fs::write(&path, b"not json").expect("the corrupt fixture is writable");
        let reply = answer(
            &target.server,
            &key,
            &target.peer_id(),
            &other_peer,
            &fact(5),
            None,
            None,
        )
        .await;
        assert!(reply.is_none(), "the control fact is still admitted");
        assert_eq!(
            std::fs::read(&path).expect("the file is still there"),
            b"not json",
            "a corrupt group-client.json is left untouched"
        );
        forget_mesh_data_dir(&target.peer_id());
    });
}

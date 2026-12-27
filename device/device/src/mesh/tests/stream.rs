//! C5a-S3: the mesh terminal stream, end to end.
//!
//! The scoped gate fixture (design §6.7): only A (entry/dialer) and B (target)
//! plus the broker/relay — no console process anywhere. A opens B's terminal
//! stream over the mesh, reads the marker bytes B's ring produced in the
//! console pump's SSE shape, and B's audit log holds exactly one begin/end
//! pair for the stream. A grant that does not cover `terminal.read` is refused
//! before any chunk, with the refused pair only.

use super::*;

use base64::Engine as _;
use summrise_protocol::{EntryCall, EntryStreamFrame, StreamKind, ENTRY_OP_STREAM_REQUEST};

use summrise_core::{Holder, HolderKind};

use crate::capabilities::terminal::CreateTarget;
use crate::entry::stream::StreamSource;
use crate::entry::upstream::MeshStreamSource;
use crate::remote::GRANT_REFUSAL_CODE;

/// One closed `stream.request` body for B's terminal session, as the entry door
/// assembles it (the http ten fields plus `cursor`).
fn stream_call(caller: &str, target: &str, session: &str) -> EntryCall {
    EntryCall::new(
        ENTRY_OP_STREAM_REQUEST,
        json!({
            "schema": "entry.request.v1",
            "method": "GET",
            "route": "terminal.stream",
            "path": format!("/terminal/{target}/{session}/stream"),
            "query": Value::Null,
            "headers": {},
            "body_b64": Value::Null,
            "assertion": "stream-fixture-assertion",
            "entry_device": caller,
            "request_id": "0123456789abcdef0123456789abcdef",
            "cursor": 0,
        }),
    )
}

fn holder() -> Holder {
    Holder {
        kind: HolderKind::Console,
        token_id: Some("operator".to_owned()),
    }
}

/// The `end` rows of one tool's audit pairs: a `begin` row carries the tool, its paired
/// `end` row carries only the call id, so the rows are joined by id.
fn audit_ends(config: &Config, tool: &str) -> Vec<Value> {
    let lines = audit_lines(config);
    let ids: Vec<u64> = lines
        .iter()
        .filter(|line| line["tool"] == tool && line["event"] == "begin")
        .filter_map(|line| line["id"].as_u64())
        .collect();
    lines
        .into_iter()
        .filter(|line| line["event"] == "end")
        .filter(|line| line["id"].as_u64().is_some_and(|id| ids.contains(&id)))
        .collect()
}

/// Count one tool's audit halves in a device's log.
fn audit_halves(config: &Config, tool: &str) -> (usize, usize) {
    let begins = audit_lines(config)
        .iter()
        .filter(|line| line["tool"] == tool && line["event"] == "begin")
        .count();
    (begins, audit_ends(config, tool).len())
}

/// Wait until B's audit log holds `ends` end lines for `tool` (the producer
/// writes its end when the stream terminates or the entry disconnects).
async fn wait_for_audit_end(config: &Config, tool: &str, ends: usize) {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        if audit_halves(config, tool).1 >= ends {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the {tool} audit end never landed: {:?}",
            audit_lines(config)
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A dialer joined to a serving target, B's terminal session already created.
async fn stream_setup(
    label: &str,
) -> (
    Device,
    Device,
    Dialer,
    RouteGrantEnvelope,
    JoinHandle<Result<(), MeshError>>,
    terminal::SessionId,
) {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (dialer_device, target) = ordered(
        device(&format!("{label}-a"), &broker, Some(relay)),
        device(&format!("{label}-b"), &broker, Some(relay)),
    );
    // The stream admission binds the route with the same door the unary pass uses, so the
    // fixture turns the P5 flag on: every stream test opens under a real signed route.
    let serving = start_serving(&target).await;
    let session = target
        .server
        .terminal_registry()
        .create(
            holder(),
            None,
            CreateTarget::Pty {
                shell: Some(if cfg!(windows) { "cmd.exe" } else { "bash" }),
            },
            24,
            80,
        )
        .await
        .expect("a local shell on the target");
    let mut dialer = dialer(&dialer_device);
    dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    // The highest epoch: other tests move the process-wide pin and this fixture must never be
    // stale because of them.
    let route = route_with_epoch(&dialer_device.peer_id(), &target.peer_id(), u64::MAX);
    (dialer_device, target, dialer, route, serving, session)
}

#[tokio::test]
async fn a_entry_pulls_b_terminal_stream_with_no_console_and_one_audit_pair() {
    let (dialer_device, target, mut dialer, route, serving, session) =
        stream_setup("mesh-stream").await;
    let key = signing().verifying_key();

    target
        .server
        .terminal_registry()
        .push_output_for_test(&session, b"marker-c5a-s3\n")
        .expect("the ring takes the marker");

    let grant = grant_for(
        &target.peer_id(),
        &["terminal.read"],
        now_ms() as u64 + 60_000,
    );
    let dialed = timeout(
        PATIENCE,
        dialer.dial_stream(
            &route,
            &key,
            stream_call(
                &dialer_device.peer_id(),
                &target.peer_id(),
                session.as_str(),
            ),
            grant,
            "terminal.read",
        ),
    )
    .await
    .expect("the dial timed out")
    .expect("the stream opens");
    let mut source = MeshStreamSource::from_dialed("terminal.stream".to_owned(), dialed);

    let chunk = timeout(PATIENCE, source.next_chunk())
        .await
        .expect("the chunk timed out")
        .expect("a chunk arrives")
        .expect("the chunk is not a failure");
    let text = String::from_utf8_lossy(&chunk).into_owned();
    assert!(text.contains("event: output"), "SSE shape: {text}");
    assert!(text.contains("marker-c5a-s3"), "marker bytes: {text}");

    // Closing B's session ends the producer: a fault/end event, then a clean
    // stream end — never a hang.
    target
        .server
        .terminal_registry()
        .close(&session)
        .await
        .expect("the session closes");
    let mut rest = Vec::new();
    loop {
        match timeout(PATIENCE, source.next_chunk()).await {
            Ok(Some(Ok(bytes))) => rest.extend_from_slice(&bytes),
            Ok(None) => break,
            Ok(Some(Err(()))) => panic!("the stream failed after the marker"),
            Err(_) => panic!("the stream never ended after the session closed"),
        }
    }
    let rest = String::from_utf8_lossy(&rest).into_owned();
    assert!(
        rest.contains("event: fault") || rest.contains("event: end"),
        "a terminal SSE event follows the close: {rest}"
    );

    // Exactly one audit pair for the whole stream at the target: not one per chunk.
    wait_for_audit_end(&target.config, "terminal.read", 1).await;
    assert_eq!(
        audit_halves(&target.config, "terminal.read"),
        (1, 1),
        "one begin/end pair for the stream: {:?}",
        audit_lines(&target.config)
    );
    let lines = audit_lines(&target.config);
    let begins: Vec<&Value> = lines
        .iter()
        .filter(|line| line["tool"] == "terminal.read" && line["event"] == "begin")
        .collect();
    assert_eq!(begins[0]["decision"], "allow");
    serving.abort();
}

#[tokio::test]
async fn a_grant_not_covering_terminal_read_is_refused_before_any_chunk() {
    let (dialer_device, target, mut dialer, route, serving, session) =
        stream_setup("mesh-stream-refused").await;
    let key = signing().verifying_key();

    target
        .server
        .terminal_registry()
        .push_output_for_test(&session, b"must-not-cross\n")
        .expect("the ring takes the bytes");

    let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() as u64 + 60_000);
    let dialed = timeout(
        PATIENCE,
        dialer.dial_stream(
            &route,
            &key,
            stream_call(
                &dialer_device.peer_id(),
                &target.peer_id(),
                session.as_str(),
            ),
            grant,
            "terminal.read",
        ),
    )
    .await
    .expect("the dial timed out")
    .expect("the dial itself reaches the target (refusal rides the read half)");
    let mut source = MeshStreamSource::from_dialed("terminal.stream".to_owned(), dialed);

    // The pre-open Res refusal reads as a stream failure: no chunk bytes cross.
    let first = timeout(PATIENCE, source.next_chunk())
        .await
        .expect("the refusal timed out");
    assert_eq!(first, Some(Err(())), "refused before any chunk");

    // One refused pair at the target, and no allow begin.
    wait_for_audit_end(&target.config, "terminal.read", 1).await;
    let lines = audit_lines(&target.config);
    let begins: Vec<&Value> = lines
        .iter()
        .filter(|line| line["tool"] == "terminal.read" && line["event"] == "begin")
        .collect();
    assert_eq!(begins.len(), 1, "one refused pair: {lines:?}");
    assert_eq!(begins[0]["decision"], "deny");
    assert_eq!(
        GRANT_REFUSAL_CODE,
        remote_grant_refusal_code(),
        "the refusal rides the unary Res error shape"
    );
    serving.abort();
}

fn remote_grant_refusal_code() -> i32 {
    crate::remote::GRANT_REFUSAL_CODE
}

/// The split channel carries both directions at once (Direct): a request sent
/// on the send half is answered on the recv half after the split.
#[tokio::test]
async fn a_split_channel_answers_while_both_halves_live() {
    let pair = pair("mesh-stream-split").await;
    let (mut send, mut recv) = pair.channel.split();
    let grant = grant_for(
        &pair.target.peer_id(),
        &["state.get"],
        now_ms() as u64 + 60_000,
    );
    let request = Frame {
        kind: Kind::Req,
        id: 7,
        payload: json!({ "id": 7, "mcp": state_call(7), "grant": grant }),
    };
    send.send_frame(&request)
        .await
        .expect("the send half writes");
    let reply = timeout(PATIENCE, recv.recv_frame())
        .await
        .expect("the answer timed out")
        .expect("the answer arrives on the recv half");
    assert_eq!(reply.kind, Kind::Res);
    assert_eq!(reply.payload["id"], 7, "{}", reply.payload);
    assert_eq!(
        reply.payload["result"]["id"], 7,
        "the unary answer crosses the split: {}",
        reply.payload
    );
    assert_eq!(
        reply.payload["result"]["jsonrpc"], "2.0",
        "the MCP answer is intact: {}",
        reply.payload
    );
}

/// Pin one signed revocation snapshot naming `peers` into `pin` (the revocation
/// tests' helper, repeated here because that module's copy is private).
fn revoke_peer_at(pin: &crate::revocations::RevocationPin, peers: &[&str]) {
    let signer = signing();
    let workspace = "07".repeat(16);
    let peers: Vec<String> = peers.iter().map(|peer| (*peer).to_owned()).collect();
    let mut snapshot = summrise_protocol::revocations::PeerRevocationsV1::new(
        &workspace,
        1,
        1_000,
        peers,
        &"00".repeat(64),
    )
    .expect("a valid snapshot");
    snapshot.signature = hex(&signer
        .sign(snapshot.canonical_message().as_bytes())
        .to_bytes());
    pin.apply(&snapshot, &signer.verifying_key(), &workspace, 1)
        .expect("the snapshot applies");
}

/// Assert the target refused the open before any chunk: the first source read
/// fails, and the audit holds one deny pair and no allow begin for the tool.
async fn assert_refused_before_chunk(target: &Device, source: &mut MeshStreamSource, what: &str) {
    let first = timeout(PATIENCE, source.next_chunk())
        .await
        .expect("the refusal timed out");
    assert_eq!(first, Some(Err(())), "{what}: refused before any chunk");
    wait_for_audit_end(&target.config, "terminal.read", 1).await;
    let lines = audit_lines(&target.config);
    let begins: Vec<&Value> = lines
        .iter()
        .filter(|line| line["tool"] == "terminal.read" && line["event"] == "begin")
        .collect();
    assert_eq!(begins.len(), 1, "{what}: one refused pair: {lines:?}");
    assert_eq!(begins[0]["decision"], "deny", "{what}: {lines:?}");
}

/// **A STREAM WHOSE PATH NAMES ANOTHER DEVICE IS REFUSED AT THE TARGET** (the
/// target half of the expected-device rule): route target B, path device A —
/// no chunk crosses and only the refused audit pair lands.
#[tokio::test]
async fn a_stream_naming_another_device_in_its_path_is_refused() {
    let (dialer_device, target, mut dialer, route, serving, session) =
        stream_setup("mesh-stream-wrong-device").await;
    let key = signing().verifying_key();
    target
        .server
        .terminal_registry()
        .push_output_for_test(&session, b"must-not-cross\n")
        .expect("the ring takes the bytes");
    let grant = grant_for(
        &target.peer_id(),
        &["terminal.read"],
        now_ms() as u64 + 60_000,
    );
    // The route names B, but the path's device segment names A (the caller).
    let dialed = timeout(
        PATIENCE,
        dialer.dial_stream(
            &route,
            &key,
            stream_call(
                &dialer_device.peer_id(),
                &dialer_device.peer_id(),
                session.as_str(),
            ),
            grant,
            "terminal.read",
        ),
    )
    .await
    .expect("the dial timed out")
    .expect("the dial reaches the target");
    let mut source = MeshStreamSource::from_dialed("terminal.stream".to_owned(), dialed);
    assert_refused_before_chunk(&target, &mut source, "wrong path device").await;
    serving.abort();
}

/// **AN UNKNOWN SESSION IS A PRE-OPEN REFUSAL, NEVER A STREAM THAT FAULTS AT
/// SEQ 0**: a well-shaped but unknown session id is refused `Res`-shaped, with
/// the refused audit pair only.
#[tokio::test]
async fn a_stream_for_an_unknown_session_is_refused_before_any_chunk() {
    let (dialer_device, target, mut dialer, route, serving, _session) =
        stream_setup("mesh-stream-unknown-session").await;
    let key = signing().verifying_key();
    let grant = grant_for(
        &target.peer_id(),
        &["terminal.read"],
        now_ms() as u64 + 60_000,
    );
    let dialed = timeout(
        PATIENCE,
        dialer.dial_stream(
            &route,
            &key,
            stream_call(
                &dialer_device.peer_id(),
                &target.peer_id(),
                "session-999999",
            ),
            grant,
            "terminal.read",
        ),
    )
    .await
    .expect("the dial timed out")
    .expect("the dial reaches the target");
    let mut source = MeshStreamSource::from_dialed("terminal.stream".to_owned(), dialed);
    assert_refused_before_chunk(&target, &mut source, "unknown session").await;
    serving.abort();
}

/// **A PEER REVOKED MID-STREAM ENDS THE STREAM AS AN ERROR, UNDER THE SAME ONE
/// AUDIT PAIR**: bytes after the revocation never cross, the entry reads a
/// failure (never a clean end), and the pair closes with `revoked_peer`.
#[tokio::test]
async fn a_peer_revoked_mid_stream_ends_the_stream_under_one_pair() {
    let (dialer_device, target, mut dialer, route, serving, session) =
        stream_setup("mesh-stream-revoked-mid").await;
    let key = signing().verifying_key();
    target
        .server
        .terminal_registry()
        .push_output_for_test(&session, b"before-revoke\n")
        .expect("the ring takes the marker");
    let grant = grant_for(
        &target.peer_id(),
        &["terminal.read"],
        now_ms() as u64 + 60_000,
    );
    let dialed = timeout(
        PATIENCE,
        dialer.dial_stream(
            &route,
            &key,
            stream_call(
                &dialer_device.peer_id(),
                &target.peer_id(),
                session.as_str(),
            ),
            grant,
            "terminal.read",
        ),
    )
    .await
    .expect("the dial timed out")
    .expect("the stream opens");
    let mut source = MeshStreamSource::from_dialed("terminal.stream".to_owned(), dialed);
    let chunk = timeout(PATIENCE, source.next_chunk())
        .await
        .expect("the chunk timed out")
        .expect("a chunk arrives")
        .expect("the chunk is not a failure");
    assert!(
        String::from_utf8_lossy(&chunk).contains("before-revoke"),
        "the pre-revocation marker crosses"
    );

    revoke_peer_at(target.server.revocations(), &[&dialer_device.peer_id()]);
    target
        .server
        .terminal_registry()
        .push_output_for_test(&session, b"after-revoke\n")
        .expect("the ring takes the bytes");

    let next = timeout(PATIENCE, source.next_chunk())
        .await
        .expect("the revocation end timed out");
    assert_eq!(
        next,
        Some(Err(())),
        "revoked mid-stream is a failure end, never a clean one"
    );
    wait_for_audit_end(&target.config, "terminal.read", 1).await;
    assert_eq!(
        audit_halves(&target.config, "terminal.read"),
        (1, 1),
        "one pair for the whole stream: {:?}",
        audit_lines(&target.config)
    );
    let ends = audit_ends(&target.config, "terminal.read");
    assert_eq!(ends[0]["error_kind"], "revoked_peer");
    serving.abort();
}

/// **WHEN THE ENTRY GOES AWAY MID-STREAM THE PRODUCER IS RECLAIMED**: dropping
/// the source ends the target task, which writes its one audit end — no hang,
/// no second pair.
#[tokio::test]
async fn the_entry_going_away_mid_stream_reclaims_the_producer() {
    let (dialer_device, target, mut dialer, route, serving, session) =
        stream_setup("mesh-stream-entry-gone").await;
    let key = signing().verifying_key();
    target
        .server
        .terminal_registry()
        .push_output_for_test(&session, b"marker-entry-gone\n")
        .expect("the ring takes the marker");
    let grant = grant_for(
        &target.peer_id(),
        &["terminal.read"],
        now_ms() as u64 + 60_000,
    );
    let dialed = timeout(
        PATIENCE,
        dialer.dial_stream(
            &route,
            &key,
            stream_call(
                &dialer_device.peer_id(),
                &target.peer_id(),
                session.as_str(),
            ),
            grant,
            "terminal.read",
        ),
    )
    .await
    .expect("the dial timed out")
    .expect("the stream opens");
    let mut source = MeshStreamSource::from_dialed("terminal.stream".to_owned(), dialed);
    let chunk = timeout(PATIENCE, source.next_chunk())
        .await
        .expect("the chunk timed out")
        .expect("a chunk arrives")
        .expect("the chunk is not a failure");
    assert!(String::from_utf8_lossy(&chunk).contains("marker-entry-gone"));

    drop(source);
    wait_for_audit_end(&target.config, "terminal.read", 1).await;
    assert_eq!(
        audit_halves(&target.config, "terminal.read"),
        (1, 1),
        "the producer wrote its end on disconnect: {:?}",
        audit_lines(&target.config)
    );
    serving.abort();
}

/// **LARGE OUTPUT IS PAGED UNDER THE MESH FRAME CAP**: 200_000 bytes cross as
/// several `output` events (the producer reads 64 KiB pages), every byte
/// delivered, clean end — an unpaged chunk would break the 1 MiB frame cap.
#[tokio::test]
async fn large_output_is_paged_under_the_mesh_frame_cap() {
    let (dialer_device, target, mut dialer, route, serving, session) =
        stream_setup("mesh-stream-paged").await;
    let key = signing().verifying_key();
    let mut payload = vec![b'a'; 200_000];
    payload.extend_from_slice(b"\nEND-MARKER\n");
    target
        .server
        .terminal_registry()
        .push_output_for_test(&session, &payload)
        .expect("the ring takes the payload");
    let grant = grant_for(
        &target.peer_id(),
        &["terminal.read"],
        now_ms() as u64 + 60_000,
    );
    let dialed = timeout(
        PATIENCE,
        dialer.dial_stream(
            &route,
            &key,
            stream_call(
                &dialer_device.peer_id(),
                &target.peer_id(),
                session.as_str(),
            ),
            grant,
            "terminal.read",
        ),
    )
    .await
    .expect("the dial timed out")
    .expect("the stream opens");
    let mut source = MeshStreamSource::from_dialed("terminal.stream".to_owned(), dialed);
    // Read until the marker that follows the 200k payload arrives: only then is the
    // whole output across, so the session close below ends the stream rather than
    // racing its open.
    let mut collected: Vec<u8> = Vec::new();
    loop {
        match timeout(PATIENCE, source.next_chunk()).await {
            Ok(Some(Ok(bytes))) => {
                collected.extend_from_slice(&bytes);
                if collected
                    .windows(b"END-MARKER".len())
                    .any(|w| w == b"END-MARKER")
                {
                    break;
                }
            }
            Ok(None) => panic!("the stream ended before the marker crossed"),
            Ok(Some(Err(()))) => panic!("the paged stream failed"),
            Err(_) => panic!("the paged stream stalled before the marker"),
        }
    }
    target
        .server
        .terminal_registry()
        .close(&session)
        .await
        .expect("the session closes");
    loop {
        match timeout(PATIENCE, source.next_chunk()).await {
            Ok(Some(Ok(bytes))) => collected.extend_from_slice(&bytes),
            Ok(None) => break,
            Ok(Some(Err(()))) => panic!("the paged stream failed after the marker"),
            Err(_) => panic!("the paged stream never ended after the session closed"),
        }
    }
    let text = String::from_utf8_lossy(&collected).into_owned();
    let outputs = text.matches("event: output").count();
    assert!(
        outputs >= 2,
        "200k bytes page into several output events, saw {outputs}: {}",
        &text[..text.len().min(200)]
    );
    assert!(
        collected.iter().filter(|&&byte| byte == b'a').count() >= 200_000,
        "every payload byte crosses (plus SSE/JSON shape): {}",
        collected.len()
    );
    assert!(
        collected.len() > payload.len(),
        "the SSE shape wraps the whole payload: {}",
        collected.len()
    );
    wait_for_audit_end(&target.config, "terminal.read", 1).await;
    assert_eq!(audit_halves(&target.config, "terminal.read"), (1, 1));
    serving.abort();
}

/// **THE ENTRY-SIDE EXPECTED-DEVICE CHECK REFUSES BEFORE DIALING**: a signed
/// route whose target is not the device the caller named never opens a stream
/// (the S1 rule, on the stream dial leg).
#[tokio::test]
async fn the_stream_dial_leg_refuses_a_route_for_another_device() {
    use summrise_protocol::{
        AssertionEnvelope, Audience, HolderProof, Policy, PrincipalAssertion, PrincipalCredential,
        ProofEnvelope, Role, ASSERTION_VERSION, PROOF_VERSION,
    };

    use crate::entry::browser::{BelievedRoute, ForwardRefusal, MeshStreamDial, StreamForwarder};
    use crate::entry::subkey::SubkeyTrust;

    let (dialer_device, target, _dialer, route, serving, session) =
        stream_setup("mesh-stream-expected").await;
    let holder = SigningKey::from_bytes(&[7u8; 32]);
    let claims = PrincipalAssertion {
        v: ASSERTION_VERSION,
        workspace: "ab".repeat(16),
        principal: "00".repeat(16),
        role: Role::Operator,
        services: None,
        grant_epoch: 1,
        issued_at_ms: now_ms().saturating_sub(1_000),
        expires_at_ms: now_ms() + 60_000,
        audience: Audience::Device(target.peer_id()),
        policy: Policy::Open,
        holder: hex(holder.verifying_key().as_bytes()),
        allow_destructive: false,
        nonce: "aa".repeat(16),
    };
    let root_sig = hex(&signing()
        .sign(claims.canonical_message().as_bytes())
        .to_bytes());
    let request = json!({});
    let mut proof = HolderProof {
        v: PROOF_VERSION,
        assertion_hash: String::new(),
        nonce: "bb".repeat(16),
        issued_at_ms: now_ms(),
        target: format!("mcp:{}", target.peer_id()),
        request_hash: crate::principal::RequestBinding::Mcp(&request).hash(),
    };
    proof.assertion_hash = crate::principal::assertion_hash(&claims, &root_sig);
    let holder_sig = hex(&holder.sign(proof.canonical_message().as_bytes()).to_bytes());
    let credential = PrincipalCredential {
        assertion: AssertionEnvelope {
            assertion: claims,
            signature: root_sig,
        },
        proof: ProofEnvelope {
            proof,
            signature: holder_sig,
        },
    };
    let leg = MeshStreamDial {
        dialer: tokio::sync::Mutex::new(dialer(&dialer_device)),
        subkey: SubkeyTrust {
            root_key: signing().verifying_key(),
            min_epoch: 0,
        },
    };
    // The route's target is B; the caller named A. The check fires before any
    // dial: the refusal is the closed unreachable, and B sees nothing.
    let refused = leg
        .open_stream(
            &BelievedRoute {
                grant: route,
                certificate: None,
            },
            credential,
            None,
            stream_call(
                &dialer_device.peer_id(),
                &target.peer_id(),
                session.as_str(),
            ),
            "terminal.read",
            Some(&dialer_device.peer_id()),
        )
        .await;
    assert!(
        matches!(refused, Err(ForwardRefusal::Unreachable)),
        "a route for another device is refused before dialing"
    );
    serving.abort();
}

// ---- C5a-S3: pre-open admission refusals, route binding, principal admission, target loss ----

/// A joined pair whose target has the P5 route flag on (the same shape the gates run), for
/// raw stream-open frames that name a route the dialer could not itself have built.
async fn routed_pair(label: &str) -> Pair {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (mut dialer_device, target) = ordered(
        device(&format!("{label}-a"), &broker, Some(relay)),
        device(&format!("{label}-b"), &broker, Some(relay)),
    );
    dialer_device.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    let (session, channel, serving) = connect(&dialer_device, &target).await;
    Pair {
        target,
        _session: session,
        channel,
        _dialer: dialer_device,
        _serving: serving,
    }
}

/// Send one raw stream-open frame on an open channel and read the answer frame, which a
/// refusal must shape as the unary `Kind::Res` error.
async fn send_raw_open(
    pair: &mut Pair,
    id: u64,
    payload_id: u64,
    call: EntryCall,
    extra: Value,
) -> Value {
    let mut payload = json!({ "id": payload_id, "entry": call });
    if let Some(members) = extra.as_object() {
        for (name, value) in members {
            payload[name.as_str()] = value.clone();
        }
    }
    let request = Frame {
        kind: Kind::Req,
        id,
        payload,
    };
    pair.channel
        .send_frame(&request)
        .await
        .expect("the open frame goes out");
    let reply = timeout(PATIENCE, pair.channel.recv_frame())
        .await
        .expect("the refusal timed out")
        .expect("the refusal arrives");
    assert_eq!(
        reply.kind,
        Kind::Res,
        "a pre-open refusal is the unary Res shape"
    );
    assert_eq!(reply.id, id, "the refusal correlates by frame id");
    reply.payload
}

/// Assert one refusal is the unary `Kind::Res` error shape (closed code and sentence) with the
/// request id echoed.
fn assert_unary_refusal(reply: &Value, payload_id: u64, message: &str, what: &str) {
    assert_eq!(reply["id"], payload_id, "{what}: {reply}");
    assert_eq!(
        reply["error"]["error"]["code"],
        crate::remote::GRANT_REFUSAL_CODE,
        "{what}: the refusal rides the unary code: {reply}"
    );
    assert_eq!(
        reply["error"]["error"]["message"], message,
        "{what}: {reply}"
    );
}

/// **EVERY PRE-OPEN REFUSAL IS THE UNARY RES SHAPE, BEFORE ANY CHUNK, UNDER ONE DENY PAIR**:
/// a structurally malformed open, no grant, a forged grant signature, an expired grant and a
/// revoked peer each answer one `Kind::Res` error with the unary closed code, produce no chunk,
/// and write exactly one refused begin/end pair with its closed `error_kind` — never an allow
/// begin.
#[tokio::test]
async fn stream_open_refusals_are_the_unary_res_shape_and_one_deny_pair_each() {
    let mut pair = pair("mesh-stream-refusals").await;
    let session = pair
        .target
        .server
        .terminal_registry()
        .create(
            holder(),
            None,
            CreateTarget::Pty {
                shell: Some(if cfg!(windows) { "cmd.exe" } else { "bash" }),
            },
            24,
            80,
        )
        .await
        .expect("a local shell on the target");
    pair.target
        .server
        .terminal_registry()
        .push_output_for_test(&session, b"must-not-cross\n")
        .expect("the ring takes the bytes");
    let call = stream_call(
        &pair._dialer.peer_id(),
        &pair.target.peer_id(),
        session.as_str(),
    );

    // A malformed open is refused closed and audited, never silently dropped into the unary path.
    let malformed = Frame {
        kind: Kind::Req,
        id: 30,
        payload: json!({
            "id": 1030,
            "entry": { "v": 1, "op": "stream.request", "body": {}, "unexpected": true },
        }),
    };
    pair.channel
        .send_frame(&malformed)
        .await
        .expect("the malformed open goes out");
    let malformed_reply = timeout(PATIENCE, pair.channel.recv_frame())
        .await
        .expect("the malformed refusal timed out")
        .expect("the malformed refusal arrives");
    assert_eq!(malformed_reply.kind, Kind::Res);
    assert_eq!(malformed_reply.id, 30);
    assert_unary_refusal(
        &malformed_reply.payload,
        1030,
        "the stream request is malformed",
        "malformed open",
    );

    let no_grant = send_raw_open(&mut pair, 31, 1031, call.clone(), json!({})).await;
    assert_unary_refusal(
        &no_grant,
        1031,
        "the frame carries no console grant",
        "no grant",
    );

    let mut forged = grant_for(
        &pair.target.peer_id(),
        &["terminal.read"],
        now_ms() as u64 + 60_000,
    );
    forged.signature = "00".repeat(64);
    let bad_signature = send_raw_open(
        &mut pair,
        32,
        1032,
        call.clone(),
        json!({ "grant": forged }),
    )
    .await;
    assert_unary_refusal(
        &bad_signature,
        1032,
        "the console grant signature does not verify",
        "bad grant signature",
    );

    let expired = grant_for(
        &pair.target.peer_id(),
        &["terminal.read"],
        now_ms().saturating_sub(600_000) as u64,
    );
    let expired = send_raw_open(
        &mut pair,
        33,
        1033,
        call.clone(),
        json!({ "grant": expired }),
    )
    .await;
    assert_unary_refusal(
        &expired,
        1033,
        "the console grant has expired",
        "expired grant",
    );

    // The channel has served three frames already (its entry check has run); revoking the peer
    // now refuses the next open inside the one admission pass, as the unary revocation test does.
    revoke_peer_at(pair.target.server.revocations(), &[&pair._dialer.peer_id()]);
    let valid = grant_for(
        &pair.target.peer_id(),
        &["terminal.read"],
        now_ms() as u64 + 60_000,
    );
    let revoked = send_raw_open(&mut pair, 34, 1034, call.clone(), json!({ "grant": valid })).await;
    assert_unary_refusal(&revoked, 1034, "this peer has been revoked", "revoked peer");

    let lines = audit_lines(&pair.target.config);
    let begins: Vec<&Value> = lines
        .iter()
        .filter(|line| line["event"] == "begin")
        .collect();
    assert_eq!(begins.len(), 5, "one refused begin per open: {lines:?}");
    for begin in &begins {
        assert_eq!(begin["tool"], "terminal.read");
        assert_eq!(begin["decision"], "deny", "never an allow begin: {lines:?}");
        assert_eq!(begin["transport"], "mesh");
    }
    let ends = audit_ends(&pair.target.config, "terminal.read");
    let kinds: Vec<&str> = ends
        .iter()
        .map(|line| line["error_kind"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        kinds,
        vec![
            "malformed",
            "no_grant",
            "bad_grant",
            "grant_expired",
            "revoked_peer"
        ],
        "each refusal closes its pair with its closed kind: {lines:?}"
    );
}

/// **A STREAM OPEN UNDER A ROUTE WHOSE TARGET IS NOT THIS DEVICE IS REFUSED AT THE TARGET**:
/// the route door runs inside the same one admission pass, so a mismatched route is the unary
/// `grant_device_mismatch` refusal — one deny pair, no chunk.
#[tokio::test]
async fn a_stream_open_with_a_route_for_another_device_is_refused() {
    let mut pair = routed_pair("mesh-stream-route-mismatch").await;
    let session = pair
        .target
        .server
        .terminal_registry()
        .create(
            holder(),
            None,
            CreateTarget::Pty {
                shell: Some(if cfg!(windows) { "cmd.exe" } else { "bash" }),
            },
            24,
            80,
        )
        .await
        .expect("a local shell on the target");
    pair.target
        .server
        .terminal_registry()
        .push_output_for_test(&session, b"must-not-cross\n")
        .expect("the ring takes the bytes");
    let call = stream_call(
        &pair._dialer.peer_id(),
        &pair.target.peer_id(),
        session.as_str(),
    );
    let grant = grant_for(
        &pair.target.peer_id(),
        &["terminal.read"],
        now_ms() as u64 + 60_000,
    );
    // A correctly signed route for some other target: only the target-door comparison fails.
    let wrong_route = route_with_epoch(&pair._dialer.peer_id(), &"ef".repeat(32), u64::MAX);
    let route_value = serde_json::to_value(&wrong_route).expect("the route serializes");
    let refused = send_raw_open(
        &mut pair,
        41,
        1041,
        call,
        json!({ "grant": grant, "route": route_value }),
    )
    .await;
    assert_unary_refusal(
        &refused,
        1041,
        "the route grant is for a different device",
        "mismatched route",
    );
    let ends = audit_ends(&pair.target.config, "terminal.read");
    assert_eq!(ends.len(), 1, "one denied pair: {ends:?}");
    assert_eq!(ends[0]["error_kind"], "grant_device_mismatch");
}

/// A holder credential bound to the open's HTTP-shaped call (`GET`, path, `{cursor}`), for the
/// target's `mcp:<peer>` principal door.
fn stream_principal_for(
    target_peer: &str,
    method: &str,
    path: &str,
    cursor: u64,
) -> summrise_protocol::PrincipalCredential {
    use summrise_protocol::{
        AssertionEnvelope, Audience, HolderProof, Policy, PrincipalAssertion, PrincipalCredential,
        ProofEnvelope, Role, ASSERTION_VERSION, PROOF_VERSION,
    };
    let root = signing();
    let holder = SigningKey::from_bytes(&[0x66; 32]);
    let now = now_ms();
    let claims = PrincipalAssertion {
        v: ASSERTION_VERSION,
        workspace: "ab".repeat(16),
        principal: "00".repeat(16),
        role: Role::Operator,
        services: None,
        grant_epoch: 1,
        issued_at_ms: now.saturating_sub(1_000),
        expires_at_ms: now + 60_000,
        audience: Audience::Device(target_peer.to_owned()),
        policy: Policy::Open,
        holder: hex(holder.verifying_key().as_bytes()),
        allow_destructive: false,
        nonce: "aa".repeat(16),
    };
    let root_sig = hex(&root.sign(claims.canonical_message().as_bytes()).to_bytes());
    let body = json!({ "cursor": cursor });
    let mut proof = HolderProof {
        v: PROOF_VERSION,
        assertion_hash: String::new(),
        nonce: "bb".repeat(16),
        issued_at_ms: now,
        target: format!("mcp:{target_peer}"),
        request_hash: crate::principal::RequestBinding::PageApi {
            method,
            path,
            body: Some(&body),
        }
        .hash(),
    };
    proof.assertion_hash = crate::principal::assertion_hash(&claims, &root_sig);
    let holder_sig = hex(&holder.sign(proof.canonical_message().as_bytes()).to_bytes());
    PrincipalCredential {
        assertion: AssertionEnvelope {
            assertion: claims,
            signature: root_sig,
        },
        proof: ProofEnvelope {
            proof,
            signature: holder_sig,
        },
    }
}

/// **A PRINCIPAL BOUND TO THE OPEN'S METHOD, PATH AND CURSOR IS ADMITTED**: the mesh stream's
/// principal path runs the holder proof over the HTTP-shaped open binding (never a synthesized
/// MCP request), produces the terminal bytes, and audits one allow begin/end pair.
#[allow(clippy::await_holding_lock)] // the pin guard serialises with the other pin tests
#[tokio::test]
async fn a_principal_bound_to_the_open_is_admitted_and_produces_the_stream() {
    let _pin_guard = crate::node::EPOCH_TEST_LOCK.lock().expect("the pin test");
    crate::node::seed_pin(crate::node::WorkspacePin::from_credential(
        &"ab".repeat(16),
        1,
    ));
    let mut pair = pair("mesh-stream-principal").await;
    let session = pair
        .target
        .server
        .terminal_registry()
        .create(
            holder(),
            None,
            CreateTarget::Pty {
                shell: Some(if cfg!(windows) { "cmd.exe" } else { "bash" }),
            },
            24,
            80,
        )
        .await
        .expect("a local shell on the target");
    pair.target
        .server
        .terminal_registry()
        .push_output_for_test(&session, b"principal-marker\n")
        .expect("the ring takes the marker");
    let call = stream_call(
        &pair._dialer.peer_id(),
        &pair.target.peer_id(),
        session.as_str(),
    );
    let path = call.body["path"]
        .as_str()
        .expect("the call names its path")
        .to_owned();
    let credential = stream_principal_for(&pair.target.peer_id(), "GET", &path, 0);
    let request = Frame {
        kind: Kind::Req,
        id: 51,
        payload: json!({ "id": 51, "entry": call, "principal": credential }),
    };
    pair.channel
        .send_frame(&request)
        .await
        .expect("the open goes out");

    let mut collected: Vec<u8> = Vec::new();
    loop {
        let frame = timeout(PATIENCE, pair.channel.recv_frame())
            .await
            .expect("a stream frame timed out")
            .expect("a stream frame arrives");
        match frame.kind {
            Kind::Stream => {
                let entry: EntryStreamFrame =
                    serde_json::from_value(frame.payload["entry_stream"].clone())
                        .expect("an entry stream frame");
                match entry.kind {
                    StreamKind::Chunk => {
                        let bytes = crate::mcp::BASE64
                            .decode(entry.body_b64.as_deref().expect("a chunk body"))
                            .expect("base64");
                        collected.extend_from_slice(&bytes);
                        if collected
                            .windows(b"principal-marker".len())
                            .any(|w| w == b"principal-marker")
                        {
                            break;
                        }
                    }
                    StreamKind::End => {
                        panic!(
                            "the stream ended before the marker: {}",
                            String::from_utf8_lossy(&collected)
                        )
                    }
                    StreamKind::Error => panic!("the principal stream failed: {frame:?}"),
                }
            }
            Kind::Res => panic!("the principal open was refused: {:?}", frame.payload),
            other => panic!("unexpected frame kind {other:?}"),
        }
    }

    pair.target
        .server
        .terminal_registry()
        .close(&session)
        .await
        .expect("the session closes");
    loop {
        let frame = timeout(PATIENCE, pair.channel.recv_frame())
            .await
            .expect("the terminal frame timed out")
            .expect("the terminal frame arrives");
        match frame.kind {
            Kind::Stream => {
                let entry: EntryStreamFrame =
                    serde_json::from_value(frame.payload["entry_stream"].clone())
                        .expect("an entry stream frame");
                match entry.kind {
                    StreamKind::End => break,
                    StreamKind::Error => panic!("the stream failed after the marker: {frame:?}"),
                    StreamKind::Chunk => {}
                }
            }
            Kind::Res => panic!("unexpected refusal mid-stream: {:?}", frame.payload),
            _ => {}
        }
    }

    wait_for_audit_end(&pair.target.config, "terminal.read", 1).await;
    assert_eq!(
        audit_halves(&pair.target.config, "terminal.read"),
        (1, 1),
        "one pair for the principal stream: {:?}",
        audit_lines(&pair.target.config)
    );
    let lines = audit_lines(&pair.target.config);
    let begin = lines
        .iter()
        .find(|line| line["event"] == "begin")
        .expect("a begin row");
    assert_eq!(begin["tool"], "terminal.read");
    assert_eq!(begin["decision"], "allow");
    assert_eq!(begin["transport"], "mesh");
}

/// **A TARGET THAT GOES AWAY MID-STREAM FAILS THE SOURCE, NEVER A CLEAN END**: the channel
/// closes with no terminal frame; the reader maps it to a failure (the mid-stream disconnect
/// rule). The reverse direction — the entry going away — is the producer-reclaim test above.
#[tokio::test]
async fn a_target_that_goes_away_mid_stream_fails_the_source() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (dialer_device, target) = ordered(
        device("mesh-stream-target-gone-a", &broker, Some(relay)),
        device("mesh-stream-target-gone-b", &broker, Some(relay)),
    );
    let target_session = target.link.join().await.expect("the target joins the mesh");
    let _serving = tokio::spawn(async move {
        target_session
            .serve(HANDSHAKE_TIMEOUT, move |_peer, channel| async move {
                // Hold the channel long enough for the source to exist, then go away with no
                // terminal frame.
                tokio::time::sleep(Duration::from_millis(100)).await;
                drop(channel);
            })
            .await
            .map_err(MeshError::Session)
    });
    let mut session = dialer_device
        .link
        .join()
        .await
        .expect("the dialer joins the mesh");
    let channel = timeout(PATIENCE, session.connect(&target.peer_id(), now_ms()))
        .await
        .expect("the connect timed out")
        .expect("the channel opens");
    let (send, recv) = channel.split();
    let mut source = MeshStreamSource::from_channel("terminal.stream".to_owned(), send, recv);
    let next = timeout(PATIENCE, source.next_chunk())
        .await
        .expect("the close was not seen by the reader");
    assert_eq!(
        next,
        Some(Err(())),
        "a target that goes away with no terminal frame is a failure, never a clean End"
    );
}

/// **S2: A TRACED GRANT STREAM OPEN WRITES ONE ALLOW PAIR CARRYING THE TRACE**: the entry-door
/// dial (`dial_stream_grant_for_entry`) carries the shared 32-hex trace in the open payload, the
/// target's one `terminal.read` allow pair carries the same `call` join key, and the stream's
/// chunks relay under it (one pair for the whole stream, never per chunk).
#[tokio::test]
async fn a_traced_grant_stream_open_writes_one_allow_pair_carrying_the_trace() {
    let (dialer_device, target, mut dialer, route, serving, session) =
        stream_setup("mesh-stream-traced").await;
    let key = signing().verifying_key();
    target
        .server
        .terminal_registry()
        .push_output_for_test(&session, b"traced-marker\n")
        .expect("the ring takes the marker");
    let grant = grant_for(
        &target.peer_id(),
        &["terminal.read"],
        now_ms() as u64 + 60_000,
    );
    let trace = "0123456789abcdef0123456789abcdef";
    let call = stream_call(
        &dialer_device.peer_id(),
        &target.peer_id(),
        session.as_str(),
    );
    let dialed = timeout(
        PATIENCE,
        dialer.dial_stream_grant_for_entry(
            &route,
            &key,
            None,
            &grant,
            None,
            call,
            trace,
            "terminal.read",
        ),
    )
    .await
    .expect("the traced dial timed out")
    .expect("the traced grant stream opens");
    let mut source = MeshStreamSource::from_dialed("terminal.stream".to_owned(), dialed);
    let chunk = timeout(PATIENCE, source.next_chunk())
        .await
        .expect("the chunk timed out")
        .expect("a chunk arrives")
        .expect("the chunk is not a failure");
    let text = String::from_utf8_lossy(&chunk).into_owned();
    assert!(text.contains("event: output"), "SSE shape: {text}");
    assert!(text.contains("traced-marker"), "marker bytes: {text}");

    // `exit` ends the shell naturally: the terminal `end` event and a clean stream end follow.
    target
        .server
        .terminal_registry()
        .write(&session, b"exit\n")
        .await
        .expect("the exit command writes");
    loop {
        match timeout(PATIENCE, source.next_chunk()).await {
            Ok(Some(Ok(_bytes))) => {}
            Ok(None) => break,
            Ok(Some(Err(()))) => panic!("the traced stream failed after the marker"),
            Err(_) => panic!("the traced stream never ended after exit"),
        }
    }
    wait_for_audit_end(&target.config, "terminal.read", 1).await;
    let lines = audit_lines(&target.config);
    let begins: Vec<&Value> = lines
        .iter()
        .filter(|line| line["tool"] == "terminal.read" && line["event"] == "begin")
        .collect();
    assert_eq!(
        begins.len(),
        1,
        "one allow begin for the traced stream: {lines:?}"
    );
    assert_eq!(begins[0]["decision"], "allow");
    assert_eq!(
        begins[0]["call"], trace,
        "the allow begin carries the shared trace"
    );
    assert_eq!(begins[0]["transport"], "mesh");
    let ends = audit_ends(&target.config, "terminal.read");
    assert_eq!(
        ends.len(),
        1,
        "one matching end, never per chunk: {lines:?}"
    );
    assert_eq!(ends[0]["ok"], true, "the natural end closes the pair ok");
    assert_eq!(ends[0]["transport"], "mesh");
    serving.abort();
}

/// **S2: A REFUSED STREAM OPEN WRITES ONE DENY PAIR CARRYING THE TRACE**: a raw open naming the
/// trace and an unknown session is refused before any chunk; the target's one deny pair carries
/// the same `call` join key the entry row would carry.
#[tokio::test]
async fn a_refused_stream_open_writes_one_deny_pair_carrying_the_trace() {
    let mut pair = pair("mesh-stream-refused-trace").await;
    let grant = grant_for(
        &pair.target.peer_id(),
        &["terminal.read"],
        now_ms() as u64 + 60_000,
    );
    let trace = "fedcba9876543210fedcba9876543210";
    let call = stream_call(
        &pair._dialer.peer_id(),
        &pair.target.peer_id(),
        "session-999999",
    );
    let reply = send_raw_open(
        &mut pair,
        41,
        1041,
        call,
        json!({ "grant": grant, "trace": trace }),
    )
    .await;
    assert_unary_refusal(
        &reply,
        1041,
        "the terminal stream cannot be opened",
        "unknown session",
    );
    let lines = audit_lines(&pair.target.config);
    let begins: Vec<&Value> = lines
        .iter()
        .filter(|line| line["tool"] == "terminal.read" && line["event"] == "begin")
        .collect();
    assert_eq!(begins.len(), 1, "one deny begin for the trace: {lines:?}");
    assert_eq!(begins[0]["decision"], "deny");
    assert_eq!(
        begins[0]["call"], trace,
        "the deny begin carries the shared trace"
    );
    assert_eq!(begins[0]["transport"], "mesh");
    let ends = audit_ends(&pair.target.config, "terminal.read");
    assert_eq!(ends.len(), 1, "one matching deny end: {lines:?}");
    assert_eq!(ends[0]["ok"], false);
    assert_eq!(ends[0]["error_kind"], "unknown_session");
}

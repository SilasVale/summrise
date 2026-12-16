//! The P5-5 principal dial tests.
//!
//! A pure move from `mesh/tests.rs`. The assertions are unchanged; the shared
//! fixtures stay in the parent test module and are reached through [`super`].

use super::*;

// ---------------------------------------------------------------------------------------
// P5-5: the browser entry's principal dial.
// ---------------------------------------------------------------------------------------

const PRINCIPAL_HOLDER_SEED: [u8; 32] = [0x66; 32];

/// A root-signed principal credential bound to `request`, for `target`'s MCP door.
///
/// The root is [`signing`], the key this fixture's mesh doors pin, so the callee's one
/// admission pass verifies it exactly as it verifies a console-minted one.
/// Also reused by the S4b target-read tests to present a principal-admitted read frame.
pub(super) fn principal_for(
    target: &str,
    request: &Value,
) -> summrise_protocol::PrincipalCredential {
    use summrise_protocol::{
        AssertionEnvelope, Audience, HolderProof, Policy, PrincipalAssertion, PrincipalCredential,
        ProofEnvelope, Role, ASSERTION_VERSION, PROOF_VERSION,
    };
    let root = signing();
    let holder = SigningKey::from_bytes(&PRINCIPAL_HOLDER_SEED);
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
        audience: Audience::Device(target.to_owned()),
        policy: Policy::Open,
        holder: hex(holder.verifying_key().as_bytes()),
        allow_destructive: false,
        nonce: "aa".repeat(16),
    };
    let root_sig = hex(&root.sign(claims.canonical_message().as_bytes()).to_bytes());
    let mut proof = HolderProof {
        v: PROOF_VERSION,
        assertion_hash: String::new(),
        nonce: "bb".repeat(16),
        issued_at_ms: now,
        target: format!("mcp:{target}"),
        request_hash: crate::principal::RequestBinding::Mcp(request).hash(),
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

/// A target that records every request payload and answers a fixed success.
///
/// It runs no admission: the dial's own checks and the frame it sends are what the test reads.
async fn recording_target(
    device: &Device,
) -> (JoinHandle<Result<(), MeshError>>, Arc<Mutex<Vec<Value>>>) {
    let session = device.link.join().await.expect("the target joins the mesh");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let serving = tokio::spawn(async move {
        session
            .serve(HANDSHAKE_TIMEOUT, move |_peer, mut channel| {
                let sink = Arc::clone(&sink);
                async move {
                    while let Ok(frame) = channel.recv_frame().await {
                        if frame.kind != Kind::Req {
                            continue;
                        }
                        sink.lock()
                            .expect("the frame record")
                            .push(frame.payload.clone());
                        let response = Frame {
                            kind: Kind::Res,
                            id: frame.id,
                            payload: json!({ "id": frame.id, "result": { "ok": true } }),
                        };
                        if channel.send_frame(&response).await.is_err() {
                            return;
                        }
                    }
                }
            })
            .await
            .map_err(MeshError::Session)
    });
    (serving, seen)
}

/// A dialer joined to `target` with the flags this fixture needs, plus its recorded frames.
async fn principal_dial_setup(
    label: &str,
) -> (
    Device,
    Device,
    Dialer,
    RouteGrantEnvelope,
    JoinHandle<Result<(), MeshError>>,
    Arc<Mutex<Vec<Value>>>,
) {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (dialer_device, target) = ordered(
        device(&format!("{label}-a"), &broker, Some(relay)),
        device(&format!("{label}-b"), &broker, Some(relay)),
    );
    let (serving, seen) = recording_target(&target).await;
    let mut dialer = dialer(&dialer_device, true);
    dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    let route = route_for(&dialer_device.peer_id(), &target.peer_id(), Vec::new());
    (dialer_device, target, dialer, route, serving, seen)
}

#[tokio::test]
async fn a_principal_dial_sends_the_principal_member_and_one_ingress_row() {
    let (dialer_device, target, mut dialer, route, serving, seen) =
        principal_dial_setup("mesh-principal").await;

    let request = state_call(401);
    let principal = principal_for(&target.peer_id(), &request);
    let dialed = timeout(
        PATIENCE,
        dialer.dial_principal(
            &route,
            &signing().verifying_key(),
            request,
            principal,
            "call-401",
        ),
    )
    .await
    .expect("the dial timed out")
    .expect("a principal dial reaches the target");

    assert_eq!(dialed.answer["result"]["ok"], true, "{}", dialed.answer);
    let frames = seen.lock().expect("the frame record");
    assert_eq!(frames.len(), 1, "one frame: {frames:?}");
    assert!(
        frames[0].get("grant").is_none(),
        "a principal dial sends no grant"
    );
    assert!(
        frames[0].get("principal").is_some(),
        "the principal travels"
    );
    assert_eq!(frames[0]["mcp"]["id"], 401);

    // One ingress/routing row at the caller, keyed by the shared call id; no authorization row.
    let lines = audit_lines(&dialer_device.config);
    assert_eq!(lines.len(), 1, "one caller row: {lines:?}");
    assert_eq!(lines[0]["event"], "begin");
    assert_eq!(lines[0]["tool"], "mesh.dial");
    assert_eq!(lines[0]["decision"], "defer");
    assert_eq!(lines[0]["transport"], "mesh");
    assert_eq!(lines[0]["peer"], target.peer_id());
    assert_eq!(lines[0]["call"], "call-401");
    serving.abort();
}

#[tokio::test]
async fn a_reused_route_is_refused_before_a_second_principal_dial() {
    let (dialer_device, target, mut dialer, route, serving, _seen) =
        principal_dial_setup("mesh-principal-reuse").await;
    let key = signing().verifying_key();

    let first = state_call(402);
    dialer
        .dial_principal(
            &route,
            &key,
            first.clone(),
            principal_for(&target.peer_id(), &first),
            "call-402",
        )
        .await
        .expect("the first dial");
    let second = state_call(403);
    let reused = dialer
        .dial_principal(
            &route,
            &key,
            second.clone(),
            principal_for(&target.peer_id(), &second),
            "call-403",
        )
        .await;
    assert!(
        matches!(reused, Err(DialError::Reused)),
        "a route is one-shot: {reused:?}"
    );
    assert_eq!(
        audit_lines(&dialer_device.config).len(),
        1,
        "a refused dial writes no second row"
    );
    serving.abort();
}

#[tokio::test]
async fn a_route_and_a_principal_yield_exactly_one_authorize_and_one_audit_pair() {
    let device = device("mesh-route-principal", "http://127.0.0.1:1", None);
    let device_id = "ab".repeat(32);
    let caller = "cd".repeat(32);
    let pin = crate::node::WorkspacePin::from_credential(&"ab".repeat(16), 1);
    let request = state_call(404);
    let route = route_with_epoch(&caller, &device_id, 1);
    let route_value = serde_json::to_value(&route).expect("the route serializes");
    let route_door = crate::remote::RouteDoor {
        route: &route_value,
        peer: &caller,
        pin: Some(pin.clone()),
    };
    let replay = crate::principal::ReplayLog::new();
    let target = format!("mcp:{device_id}");
    let principal_door = remote::PrincipalDoor {
        target: &target,
        pin: Some(pin),
        replay: &replay,
        root_key: Some(signing().verifying_key()),
        subkey_min_epoch: 0,
    };
    let payload = json!({
        "id": 7,
        "mcp": request.clone(),
        "principal": principal_for(&device_id, &request),
        "route": route_value,
    });

    crate::mcp::reset_authorize_calls();
    let reply = answer(
        &device.server,
        &signing().verifying_key(),
        &device_id,
        &caller,
        &payload,
        Some(&route_door),
        Some(&principal_door),
    )
    .await
    .expect("the call is answered");
    assert_eq!(reply["result"]["id"], 404, "{reply}");
    assert_eq!(
        crate::mcp::authorize_calls(),
        1,
        "one authorize for one call"
    );
    let lines = audit_lines(&device.config);
    assert_eq!(lines.len(), 2, "one begin and one end: {lines:?}");
    assert_eq!(lines[0]["event"], "begin");
    assert_eq!(lines[0]["decision"], "allow");
    assert_eq!(lines[1]["event"], "end");
    assert_eq!(lines[1]["ok"], true);
}

/// E2E over the shipped halves: two devices that are both serving dial each other in turn,
/// each time on a signed one-shot route, and each callee's audit holds exactly one
/// begin/end pair for the call - same audit id, the trace the begin names minted from that
/// id, and the authenticated peer both halves carry. The single-direction cases above pin
/// each half alone (a serving device second-session dial, one route dial, one audit pair);
/// this pins the two directions composed: both serving at once, both dialing, and neither
/// callee nor caller record bleeding into the other direction's pair.
#[tokio::test]
async fn two_serving_devices_dial_each_other_and_each_callee_audits_one_traced_pair() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (a, b) = ordered(
        device("mesh-e2e-mutual-a", &broker, Some(relay)),
        device("mesh-e2e-mutual-b", &broker, Some(relay)),
    );
    // Both devices serve, with the route door on: each direction's callee checks the route
    // the caller's dialer already checked.
    let mut a = a;
    let mut b = b;
    a.link.route = true;
    b.link.route = true;
    let _a_serving = start_serving(&a).await;
    let _b_serving = start_serving(&b).await;

    // The callee's pair for one `state.get` call from `caller_peer`, and nothing else: one
    // begin and its end, sharing the audit id the begin's trace (`call`) is minted from,
    // both naming the authenticated caller peer over the mesh transport.
    fn callee_pair(device: &Device, caller_peer: &str) -> (u64, String) {
        // The `end` line carries no tool name - the pair is joined on its audit id, which is
        // what a reader of this log does for every call.
        let all = audit_lines(&device.config);
        let begins: Vec<Value> = all
            .iter()
            .filter(|line| line["event"] == "begin" && line["tool"] == "state.get")
            .cloned()
            .collect();
        assert_eq!(begins.len(), 1, "one state.get begin: {all:?}");
        let ends: Vec<Value> = all
            .iter()
            .filter(|line| line["event"] == "end" && line["id"] == begins[0]["id"])
            .cloned()
            .collect();
        assert_eq!(ends.len(), 1, "one end for that begin: {all:?}");
        let lines = [begins[0].clone(), ends[0].clone()];
        assert_eq!(lines[0]["decision"], "allow");
        assert_eq!(lines[1]["ok"], true);
        assert_eq!(
            lines[0]["id"], lines[1]["id"],
            "the pair shares one audit id: {lines:?}"
        );
        let id = lines[0]["id"].as_u64().expect("the audit id is a number");
        let trace = lines[0]["call"]
            .as_str()
            .expect("the begin line names its trace")
            .to_owned();
        assert_eq!(
            trace,
            format!("call-{id}"),
            "the begin trace is minted from the pair's id: {lines:?}"
        );
        assert_eq!(lines[0]["peer"], caller_peer, "{lines:?}");
        assert_eq!(lines[1]["peer"], caller_peer, "{lines:?}");
        assert_eq!(lines[0]["transport"], "mesh", "{lines:?}");
        assert_eq!(lines[1]["transport"], "mesh", "{lines:?}");
        (id, trace)
    }

    crate::mcp::reset_authorize_calls();

    // A dials B on a signed one-shot route.
    let mut a_dialer = dialer(&a, true);
    a_dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    let route_ab = route_with_epoch(&a.peer_id(), &b.peer_id(), u64::MAX);
    let grant_b = grant_for(&b.peer_id(), &["state.get"], now_ms() + 60_000);
    let dialed_ab = timeout(
        PATIENCE,
        a_dialer.dial(
            &route_ab,
            &signing().verifying_key(),
            state_call(501),
            Some(grant_b),
            "call-501",
        ),
    )
    .await
    .expect("the A-to-B dial timed out")
    .expect("A dials the serving B on the signed route");
    assert_eq!(
        dialed_ab.answer["result"]["id"], 501,
        "{}",
        dialed_ab.answer
    );
    assert_eq!(dialed_ab.peer_id, b.peer_id());

    // B dials A back, on its own signed one-shot route, while A is still serving.
    let mut b_dialer = dialer(&b, true);
    b_dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    let route_ba = route_with_epoch(&b.peer_id(), &a.peer_id(), u64::MAX);
    let grant_a = grant_for(&a.peer_id(), &["state.get"], now_ms() + 60_000);
    let dialed_ba = timeout(
        PATIENCE,
        b_dialer.dial(
            &route_ba,
            &signing().verifying_key(),
            state_call(502),
            Some(grant_a),
            "call-502",
        ),
    )
    .await
    .expect("the B-to-A dial timed out")
    .expect("B dials the serving A on the signed route");
    assert_eq!(
        dialed_ba.answer["result"]["id"], 502,
        "{}",
        dialed_ba.answer
    );
    assert_eq!(dialed_ba.peer_id, a.peer_id());

    // One authorize per direction, counted where it ran: both callees, same process here.
    assert_eq!(
        crate::mcp::authorize_calls(),
        2,
        "one authorize for each direction's call"
    );

    // Each callee wrote exactly its own pair, against the other's authenticated peer key.
    // The trace is minted per device process from that device's audit counter, so the two
    // in-process devices may mint the same `call-{id}` spelling for their own pairs; what
    // must hold is each pair's internal consistency (checked in `callee_pair`) and that the
    // pairs name opposite peers.
    let (_b_id, _b_trace) = callee_pair(&b, &a.peer_id());
    let (_a_id, _a_trace) = callee_pair(&a, &b.peer_id());

    // Each caller left its one defer ingress row under the call name the dial carried,
    // naming the peer the route named - and no second ingress row from the other direction.
    for (device, target_peer, call) in
        [(&a, b.peer_id(), "call-501"), (&b, a.peer_id(), "call-502")]
    {
        let ingress: Vec<Value> = audit_lines(&device.config)
            .into_iter()
            .filter(|line| line["tool"] == "mesh.dial")
            .collect();
        assert_eq!(ingress.len(), 1, "one caller ingress row: {ingress:?}");
        assert_eq!(ingress[0]["decision"], "defer", "{ingress:?}");
        assert_eq!(ingress[0]["call"], call, "{ingress:?}");
        assert_eq!(ingress[0]["peer"], target_peer, "{ingress:?}");
    }
}

/// A subkey-signed route, dialed through `dial_principal_for_entry` with its derived key and
/// certificate, reaches the target carrying the certificate beside the envelope - and the
/// target's own admission pass, fed the recorded wire payload, admits it. One exercise proves
/// the dial leg's derived-key check, the payload sibling, and the target chain-check.
#[tokio::test]
async fn a_subkey_signed_route_dials_and_is_admitted_at_the_target() {
    let (dialer_device, target, mut dialer, _route, serving, seen) =
        principal_dial_setup("mesh-principal-subkey").await;

    let subkey = SigningKey::from_bytes(&[0x77; 32]);
    // `route_with_epoch` carries the one candidate the target's wire reader requires (the
    // recording setup's empty-candidate route dials fine but is refused whole at the target).
    let root_route = route_with_epoch(&dialer_device.peer_id(), &target.peer_id(), 1);
    let signature = hex(&subkey
        .sign(root_route.canonical_message().as_bytes())
        .to_bytes());
    let route = RouteGrantEnvelope {
        signature,
        ..root_route
    };
    let certificate =
        summrise_protocol::sign_subkey(&signing(), 1, &subkey.verifying_key(), now_ms());
    let derived = subkey.verifying_key();

    let request = state_call(405);
    let principal = principal_for(&target.peer_id(), &request);
    let dialed = timeout(
        PATIENCE,
        dialer.dial_principal_for_entry(
            &route,
            &derived,
            Some(&certificate),
            None,
            request,
            principal,
            "call-405",
        ),
    )
    .await
    .expect("the dial timed out")
    .expect("a subkey-signed route dials under its derived key");
    assert_eq!(dialed.answer["result"]["ok"], true, "{}", dialed.answer);

    // The certificate rode the wire as a sibling of the envelope inside the route value.
    let payload = {
        let frames = seen.lock().expect("the frame record");
        assert_eq!(frames.len(), 1, "one frame: {frames:?}");
        assert_eq!(
            frames[0]["route"]["subkey"],
            certificate.to_value(),
            "the dial re-attaches the certificate beside the envelope"
        );
        assert!(
            frames[0].get("subkey").is_none(),
            "no principal certificate was handed to this dial: {frames:?}",
        );
        assert_eq!(frames[0]["route"]["signature"], route.signature);
        frames[0].clone()
    };

    // The target admits that exact wire payload: route door and principal door with explicit
    // pins, as `a_route_and_a_principal_yield_exactly_one_authorize_and_one_audit_pair` drives
    // it - the chain-check inside `admit_route` reads the sibling from the route value.
    let device = device("mesh-principal-subkey-target", "http://127.0.0.1:1", None);
    let pin = crate::node::WorkspacePin::from_credential(&"ab".repeat(16), 1);
    let route_value = payload["route"].clone();
    let route_door = crate::remote::RouteDoor {
        route: &route_value,
        peer: &dialer_device.peer_id(),
        pin: Some(pin.clone()),
    };
    let replay = crate::principal::ReplayLog::new();
    let principal_target = format!("mcp:{}", target.peer_id());
    let principal_door = remote::PrincipalDoor {
        target: &principal_target,
        pin: Some(pin),
        replay: &replay,
        root_key: Some(signing().verifying_key()),
        subkey_min_epoch: 0,
    };

    crate::mcp::reset_authorize_calls();
    let reply = answer(
        &device.server,
        &signing().verifying_key(),
        &target.peer_id(),
        &dialer_device.peer_id(),
        &payload,
        Some(&route_door),
        Some(&principal_door),
    )
    .await
    .expect("the call is answered");
    assert_eq!(reply["result"]["id"], 405, "{reply}");
    assert_eq!(
        crate::mcp::authorize_calls(),
        1,
        "one authorize: the chained route bound, then the one pass decided"
    );
    serving.abort();
}

/// One entry dial, two certificates: the route's certificate rides inside the route value
/// (the Step 3 carriage) and the principal assertion's certificate rides at the payload top
/// level (the frame's `subkey` member). The slots are distinct members of distinct objects,
/// so a frame can carry both chains at once.
#[tokio::test]
async fn a_principal_dial_attaches_both_the_route_and_principal_certificates() {
    let (dialer_device, target, mut dialer, _route, serving, seen) =
        principal_dial_setup("mesh-principal-both-certs").await;

    let route_subkey = SigningKey::from_bytes(&[0x77; 32]);
    let root_route = route_with_epoch(&dialer_device.peer_id(), &target.peer_id(), 1);
    let signature = hex(&route_subkey
        .sign(root_route.canonical_message().as_bytes())
        .to_bytes());
    let route = RouteGrantEnvelope {
        signature,
        ..root_route
    };
    let route_certificate =
        summrise_protocol::sign_subkey(&signing(), 1, &route_subkey.verifying_key(), now_ms());

    // A different key, a different certificate: the assertion's own chain.
    let assertion_subkey = SigningKey::from_bytes(&[0x78; 32]);
    let principal_certificate =
        summrise_protocol::sign_subkey(&signing(), 1, &assertion_subkey.verifying_key(), now_ms());
    assert_ne!(principal_certificate, route_certificate);

    let request = state_call(406);
    let principal = principal_for(&target.peer_id(), &request);
    let dialed = timeout(
        PATIENCE,
        dialer.dial_principal_for_entry(
            &route,
            &route_subkey.verifying_key(),
            Some(&route_certificate),
            Some(&principal_certificate),
            request,
            principal,
            "call-406",
        ),
    )
    .await
    .expect("the dial timed out")
    .expect("both certificates ride one dial");
    assert_eq!(dialed.answer["result"]["ok"], true, "{}", dialed.answer);

    let frames = seen.lock().expect("the frame record");
    assert_eq!(frames.len(), 1, "one frame: {frames:?}");
    assert_eq!(
        frames[0]["subkey"],
        principal_certificate.to_value(),
        "the assertion certificate at the payload top level"
    );
    assert_eq!(
        frames[0]["route"]["subkey"],
        route_certificate.to_value(),
        "the route certificate inside the route value"
    );
    serving.abort();
}

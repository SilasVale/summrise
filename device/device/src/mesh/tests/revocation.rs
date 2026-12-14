//! The C2-5 peer revocation tests.
//!
//! A pure move from `mesh/tests.rs`. The assertions are unchanged; the shared
//! fixtures stay in the parent test module and are reached through [`super`].

use super::*;

// ---- C2-5: peer revocation ----

/// Pin one signed revocation snapshot naming `peers` into `pin`.
fn revoke(pin: &crate::revocations::RevocationPin, peers: &[&str]) {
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

#[tokio::test]
async fn a_revoked_peer_channel_is_refused_before_a_frame() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (dialer, target) = ordered(
        device("mesh-revoked-entry-a", &broker, Some(relay)),
        device("mesh-revoked-entry-b", &broker, Some(relay)),
    );
    revoke(target.server.revocations(), &[&dialer.peer_id()]);
    let (_session, mut channel, _serving) = connect(&dialer, &target).await;
    let read = timeout(PATIENCE, channel.recv_frame())
        .await
        .expect("the close is bounded");
    assert!(
        read.is_err(),
        "a revoked peer's channel is closed before a frame is read: {read:?}"
    );
}

#[tokio::test]
async fn a_revoked_peer_frame_is_one_admit_pass_one_audit_row() {
    let mut pair = pair("mesh-revoked-admit").await;
    // One warm-up exchange proves the channel's handler is already in its read loop: the
    // entry check has run, so the next frame reaches the admission pass.
    let warmup = pair
        .exchange(json!({ "id": 6, "mcp": state_call(400) }))
        .await;
    assert!(
        warmup.get("error").is_some(),
        "a grantless frame is refused, not run: {warmup}"
    );
    revoke(pair.target.server.revocations(), &[&pair._dialer.peer_id()]);
    crate::mcp::reset_authorize_calls();
    let before = audit_lines(&pair.target.config).len();
    let reply = pair
        .ask(
            state_call(401),
            Some(grant_for(
                &pair.target.peer_id(),
                &["state.get"],
                now_ms() + 60_000,
            )),
        )
        .await;
    assert!(
        reply.get("error").is_some(),
        "the frame is refused, not run: {reply}"
    );
    assert_eq!(
        reply["error"]["error"]["code"],
        remote::GRANT_REFUSAL_CODE,
        "{reply}"
    );
    assert_eq!(
        crate::mcp::authorize_calls(),
        0,
        "the refusal never reaches the one authorize"
    );
    let lines = audit_lines(&pair.target.config);
    let written = &lines[before..];
    assert_eq!(written.len(), 2, "exactly one begin/end pair: {written:?}");
    assert_eq!(written[0]["event"], "begin");
    assert_eq!(written[0]["decision"], "deny");
    assert_eq!(written[1]["event"], "end");
    assert_eq!(written[1]["error_kind"], "revoked_peer");
}

#[tokio::test]
async fn a_revoked_target_is_not_dialled() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (dialer_device, target) = ordered(
        device("mesh-revoked-dial-a", &broker, Some(relay)),
        device("mesh-revoked-dial-b", &broker, Some(relay)),
    );
    let _target_serving = start_serving(&target).await;
    revoke(dialer_device.server.revocations(), &[&target.peer_id()]);
    let mut dialer = dialer(&dialer_device, true);
    dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    let route = route_for(&dialer_device.peer_id(), &target.peer_id(), Vec::new());
    let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
    let error = dialer
        .dial(
            &route,
            &signing().verifying_key(),
            state_call(402),
            Some(grant),
            "call-402",
        )
        .await
        .expect_err("a revoked target is not dialled");
    assert!(matches!(error, DialError::RevokedPeer), "{error}");
    assert!(!dialer.has_session(), "no second session was opened");
    let lines = audit_lines(&dialer_device.config);
    assert_eq!(lines.len(), 1, "one ingress row: {lines:?}");
    assert_eq!(lines[0]["tool"], "mesh.dial");
    assert_eq!(lines[0]["refused"], "revoked_peer");
}

#[tokio::test]
async fn a_non_revoked_peer_is_unaffected() {
    let mut pair = pair("mesh-revoked-other").await;
    revoke(pair.target.server.revocations(), &[&"ef".repeat(32)]);
    let reply = pair
        .ask(
            state_call(403),
            Some(grant_for(
                &pair.target.peer_id(),
                &["state.get"],
                now_ms() + 60_000,
            )),
        )
        .await;
    assert!(reply.get("result").is_some(), "{reply}");
}

#[tokio::test]
async fn a_device_with_its_own_id_revoked_stops_serving() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (dialer, target) = ordered(
        device("mesh-revoked-self-a", &broker, Some(relay)),
        device("mesh-revoked-self-b", &broker, Some(relay)),
    );
    revoke(target.server.revocations(), &[&target.peer_id()]);
    let (_session, mut channel, _serving) = connect(&dialer, &target).await;
    let read = timeout(PATIENCE, channel.recv_frame())
        .await
        .expect("the close is bounded");
    assert!(
        read.is_err(),
        "a device whose own identity is revoked stops serving: {read:?}"
    );
}

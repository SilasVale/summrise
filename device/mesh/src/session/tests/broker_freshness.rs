use super::*;

#[tokio::test]
async fn a_broker_that_never_answers_is_a_typed_timeout_at_the_configured_bound() {
    let broker = start_stalling_broker().await;
    let peer = Identity::generate().public_hex();
    let lookup_timeout_ms = 150;

    let mut dialer = MeshSession::join(
        Identity::generate(),
        MeshConfig {
            brokers: vec![BrokerEndpoint::parse(&broker).expect("a broker endpoint")],
            relays: Vec::new(),
            bind: loopback(),
            stun_server: None,
            punch_timeout_ms: 5_000,
            lookup_timeout_ms,
            broker_trust: BrokerTrust::default(),
        },
    )
    .await
    .expect("the stalling broker answers a registration");

    let started = Instant::now();
    let error = timeout(PATIENCE, dialer.connect(&peer, now_ms()))
        .await
        .expect("a broker that never answers must not hang a connect")
        .expect_err("a broker that never answers has no candidates");
    let elapsed = started.elapsed();

    assert!(
        matches!(error, SessionError::Rendezvous(RendezvousError::Timeout)),
        "expected a typed rendezvous timeout, got {error:?}"
    );
    assert!(
        elapsed >= Duration::from_millis(lookup_timeout_ms),
        "the lookup timed out before its configured bound: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "the lookup must use its configured {lookup_timeout_ms} ms bound, \
         not the 5 s path deadline: {elapsed:?}"
    );
    assert_eq!(
        dialer.path(),
        PathState::Rendezvous,
        "a transport timeout must not tick the path past a deadline it never reached"
    );
}

#[tokio::test]
async fn an_expired_registration_is_a_typed_error_not_a_hang() {
    let broker = start_broker().await;
    let (dialer_identity, expired_identity) = dialer_and_listener();
    let expired = expired_identity.public_hex();

    let mut dialer = MeshSession::join(dialer_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
        .await
        .expect("the dialer joins");
    // A one-millisecond ttl and a minute between refreshes: by the time the
    // dialer looks, the broker's answer is a 404.
    let _expired = MeshSession::join_with_ttl(
        expired_identity,
        config(&broker, None, DIRECT_TIMEOUT_MS),
        1,
        60_000,
    )
    .await
    .expect("the expired session joins");
    tokio::time::sleep(Duration::from_millis(20)).await;

    let error = timeout(PATIENCE, dialer.connect(&expired, now_ms()))
        .await
        .expect("connect must not hang when the lookup is a 404")
        .expect_err("an expired registration is not a peer");

    match error {
        SessionError::UnknownPeer(peer) => assert_eq!(peer, expired),
        other => panic!("expected UnknownPeer, got {other:?}"),
    }
}

#[tokio::test]
async fn a_joined_session_keeps_its_registration_fresh() {
    let broker = start_broker().await;
    let listener_identity = Identity::generate();
    let listener_peer = listener_identity.public_hex();

    let _listener = MeshSession::join_with_ttl(
        listener_identity,
        config(&broker, None, DIRECT_TIMEOUT_MS),
        200,
        50,
    )
    .await
    .expect("the listener joins");

    // Past the 200 ms ttl by 150 ms. Without the refresh task the broker
    // would answer 404; with it, the last re-signing is at most one
    // refresh period old.
    tokio::time::sleep(Duration::from_millis(350)).await;

    // Poll instead of a one-shot lookup (L3021): under full-workspace
    // parallel load the 50 ms refresh tick can be starved past the
    // 200 ms ttl, so a single lookup can land in the gap and answer 404
    // even though the refresh task is alive (the L2832 flake). The
    // refresh re-registers on every tick, so a live task republishes
    // within a tick or two and the poll sees it; a dead one never
    // republishes and the deadline below still fails the test. The
    // 350 ms sleep stays load-bearing: it puts us past the initial
    // registration's ttl, so an early Ok cannot be that registration.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let lookup = Rendezvous::new(Identity::generate(), Vec::new(), REGISTRATION_TTL_MS)
            .lookup(&broker, &listener_peer)
            .await;
        if lookup.is_ok() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the refresh task must keep the registration findable: {lookup:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

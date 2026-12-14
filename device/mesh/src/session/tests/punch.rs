use super::*;

#[tokio::test]
async fn a_blackholed_first_candidate_still_opens_directly_via_the_second() {
    let broker = start_broker().await;
    let (dialer_identity, listener_identity) = dialer_and_listener();
    let listener_peer = listener_identity.public_hex();
    let listener_key = listener_identity.public_bytes();

    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config(&broker, None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the listener joins"),
    );
    let serve = spawn_serve(&listener, |_peer_id, channel| echo_frames(channel));

    let live = listener
        .endpoint
        .local_addr()
        .expect("the listener's bound address");
    // A bound UDP socket that reads nothing: QUIC's handshake packets
    // reach the kernel and go no further, so this candidate is a black
    // hole rather than a port that refuses.
    let blackhole = UdpSocket::bind(loopback())
        .await
        .expect("a bound, silent UDP socket");
    let blackhole_addr = blackhole.local_addr().expect("the silent address");
    Rendezvous::new(
        listener_identity.clone(),
        vec![
            Candidate::new(CandidateKind::Udp, blackhole_addr.to_string(), now_ms()),
            Candidate::new(CandidateKind::Udp, live.to_string(), now_ms()),
        ],
        REGISTRATION_TTL_MS,
    )
    .register(&broker)
    .await
    .expect("the two candidates are registered");

    let mut dialer = MeshSession::join(dialer_identity.clone(), config(&broker, None, 3_000))
        .await
        .expect("the dialer joins");

    let started = Instant::now();
    let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
        .await
        .expect("the two-candidate connect timed out")
        .expect("the live second candidate opens a direct channel");

    assert!(channel.is_direct());
    assert_eq!(channel.peer(), listener_key);
    assert_eq!(dialer.path(), PathState::Direct);
    assert!(
        started.elapsed() >= Duration::from_millis(MIN_CANDIDATE_SLICE_MS),
        "the blackholed first candidate must get its own slice before the \
         second is tried, not be abandoned immediately"
    );

    echo_once(&mut channel, 33).await;
    serve.abort();
    drop(blackhole);
}

#[tokio::test]
async fn a_connect_dropped_at_the_punch_does_not_wedge_the_next_one() {
    let broker = start_broker().await;
    let (dialer_identity, listener_identity) = dialer_and_listener();
    let listener_peer = listener_identity.public_hex();

    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config(&broker, None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the listener joins"),
    );
    let serve = spawn_serve(&listener, |_peer_id, channel| echo_frames(channel));
    let live = listener
        .endpoint
        .local_addr()
        .expect("the listener's bound address");

    // A bound UDP socket that reads nothing: the first connect enters the
    // punch and stays there until its future is dropped.
    let blackhole = UdpSocket::bind(loopback())
        .await
        .expect("a bound, silent UDP socket");
    Rendezvous::new(
        listener_identity.clone(),
        vec![Candidate::new(
            CandidateKind::Udp,
            blackhole
                .local_addr()
                .expect("the silent address")
                .to_string(),
            now_ms(),
        )],
        REGISTRATION_TTL_MS,
    )
    .register(&broker)
    .await
    .expect("the black hole is registered");

    let mut dialer = MeshSession::join(dialer_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
        .await
        .expect("the dialer joins");

    // `timeout` drops the connect future inside the punch — the same thing
    // a caller's own deadline does.
    let cancelled = timeout(
        Duration::from_millis(200),
        dialer.connect(&listener_peer, now_ms()),
    )
    .await;
    assert!(
        cancelled.is_err(),
        "the first connect must still be punching when it is dropped"
    );
    assert_eq!(
        dialer.path(),
        PathState::Punching,
        "the dropped attempt must have reached the punch"
    );

    // The peer is now reachable at its live address. A path that treats a
    // cancelled punch as terminal answers `Stalled(Punching)` here instead.
    Rendezvous::new(
        listener_identity,
        vec![Candidate::new(
            CandidateKind::Udp,
            live.to_string(),
            now_ms(),
        )],
        REGISTRATION_TTL_MS,
    )
    .register(&broker)
    .await
    .expect("the live candidate is registered");

    let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
        .await
        .expect("the reconnect after a cancelled punch timed out")
        .expect("a cancelled punch must not wedge the path");
    assert!(channel.is_direct());
    assert_eq!(dialer.path(), PathState::Direct);

    echo_once(&mut channel, 81).await;
    serve.abort();
    drop(blackhole);
}

#[tokio::test]
async fn serve_keeps_serving_a_second_peer_after_the_first_disconnects() {
    let broker = start_broker().await;
    let listener_identity = Identity::generate();
    let listener_peer = listener_identity.public_hex();
    let listener_key = listener_identity.public_bytes();

    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config(&broker, None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the listener joins"),
    );
    let (seen_tx, mut seen_rx) = mpsc::unbounded_channel::<String>();
    let serve = spawn_serve(&listener, move |peer_id, channel| {
        let seen_tx = seen_tx.clone();
        async move {
            let _ = seen_tx.send(peer_id);
            echo_frames(channel).await;
        }
    });

    let first_identity = dialer_for(&listener_key);
    let first_peer = first_identity.public_hex();
    let mut first_session = MeshSession::join(
        first_identity.clone(),
        config(&broker, None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the first dialer joins");
    let mut first = timeout(PATIENCE, first_session.connect(&listener_peer, now_ms()))
        .await
        .expect("the first connect timed out")
        .expect("the first peer gets a channel");
    echo_once(&mut first, 41).await;
    assert_eq!(
        timeout(PATIENCE, seen_rx.recv())
            .await
            .expect("the first handler was never called")
            .as_deref(),
        Some(first_peer.as_str())
    );
    drop(first);
    tokio::time::sleep(Duration::from_millis(50)).await;

    let second_identity = dialer_for(&listener_key);
    let second_peer = second_identity.public_hex();
    let mut second_session = MeshSession::join(
        second_identity.clone(),
        config(&broker, None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the second dialer joins");
    let mut second = timeout(PATIENCE, second_session.connect(&listener_peer, now_ms()))
        .await
        .expect("the second connect timed out")
        .expect("the second peer gets a channel after the first disconnects");
    assert!(second.is_direct());
    echo_once(&mut second, 42).await;
    assert_eq!(
        timeout(PATIENCE, seen_rx.recv())
            .await
            .expect("the second handler was never called")
            .as_deref(),
        Some(second_peer.as_str())
    );

    serve.abort();
}

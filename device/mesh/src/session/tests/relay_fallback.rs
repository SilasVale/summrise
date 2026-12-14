use super::*;

#[tokio::test]
async fn a_dead_candidate_falls_back_to_the_relay_and_echoes() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (dialer_identity, listener_identity) = dialer_and_listener();
    let dialer_peer = dialer_identity.public_hex();
    let listener_peer = listener_identity.public_hex();

    let mut dialer = MeshSession::join(
        dialer_identity.clone(),
        config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");
    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
        )
        .await
        .expect("the listener joins"),
    );
    // THE SHAPE THE PRODUCT HAS: a device serves, it does not dial. The session id is random and
    // travels in the signed request, so the serving side can only learn it by consuming that
    // request — which is exactly what `serve` does. Two dialers in the same room was only ever
    // possible because the id was derivable from the keys.
    let served = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let serving = {
        let served = std::sync::Arc::clone(&served);
        spawn_serve(&listener, move |_peer, channel| {
            let served = std::sync::Arc::clone(&served);
            async move {
                let mut kept = served.lock().await;
                kept.push(channel.peer_id().to_owned());
            }
        })
    };

    // The listener still answers on its bound address, but its published
    // candidate is a UDP socket that reads nothing: the dialer's QUIC
    // handshake can never complete, so the punch must time out.
    let dead = UdpSocket::bind(loopback()).await.expect("a dead UDP port");
    Rendezvous::new(
        listener_identity.clone(),
        vec![Candidate::new(
            CandidateKind::Udp,
            dead.local_addr().expect("the dead address").to_string(),
            now_ms(),
        )],
        REGISTRATION_TTL_MS,
    )
    .register(&broker)
    .await
    .expect("the dead candidate is registered");

    let dialer_channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
        .await
        .expect("the relay connect timed out")
        .expect("the dialer falls back to the relay");

    assert_eq!(dialer.path(), PathState::Relayed);
    assert!(!dialer_channel.is_direct());

    // The serving side joined the room named in the request and accepted the session.
    timeout(PATIENCE, async {
        loop {
            if !served.lock().await.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the listener serves the relayed session");
    assert_eq!(
        served.lock().await.first().map(String::as_str),
        Some(dialer_peer.as_str())
    );
    serving.abort();
}

#[tokio::test]
async fn a_refusing_relay_is_a_typed_error_and_counts_as_a_close() {
    let broker = start_broker().await;
    let (dialer_identity, listener_identity) = dialer_and_listener();
    let listener_peer = listener_identity.public_hex();

    // No candidates: the punch fails immediately, so the fallback is
    // ordered without spending a candidate slice. This test is about the
    // relay's accounting, not the punch's timing.
    Rendezvous::new(listener_identity, Vec::new(), REGISTRATION_TTL_MS)
        .register(&broker)
        .await
        .expect("the peer registers with no direct candidates");

    // Bind a port and drop it: connecting there is refused, not blackholed.
    let refusing = TcpListener::bind(loopback())
        .await
        .expect("a loopback listener");
    let refusing_address = refusing.local_addr().expect("the bound address");
    drop(refusing);

    let mut dialer = MeshSession::join(
        dialer_identity,
        config(&broker, Some(refusing_address), DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");

    // Each attempt is a fallback that never opened a channel. Jumping the
    // caller's clock past the stable window between attempts is what makes
    // the accounting visible: a relay marked connected before it opened
    // would look stable and reset the retry budget to 1 every time.
    let mut now = now_ms();
    for attempt in 1..=6u8 {
        let error = timeout(PATIENCE, dialer.connect(&listener_peer, now))
            .await
            .unwrap_or_else(|_| panic!("dead-relay connect {attempt} hung"))
            .expect_err("a refusing relay cannot produce a channel");
        assert!(
            matches!(
                error,
                SessionError::Relay(RelayError::Io(std::io::ErrorKind::ConnectionRefused))
            ),
            "attempt {attempt}: the refusal must stay typed, got {error:?}"
        );
        assert!(
            matches!(dialer.path(), PathState::Rendezvous | PathState::Closed),
            "attempt {attempt}: a relay that never opened must not remain the path, got {:?}",
            dialer.path()
        );
        now = now.saturating_add(STABLE_WINDOW_MS + 1_000);
    }
    assert_eq!(
        dialer.path(),
        PathState::Closed,
        "six dead-relay attempts must exhaust the budget, not reset it"
    );

    let exhausted = timeout(PATIENCE, dialer.connect(&listener_peer, now))
        .await
        .expect("the exhausted connect hung")
        .expect_err("an exhausted path cannot produce a channel");
    assert!(
        matches!(exhausted, SessionError::Exhausted),
        "expected Exhausted, got {exhausted:?}"
    );
}

#[tokio::test]
async fn a_served_session_meets_a_relayed_connect_without_connecting() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let listener_identity = Identity::generate();
    let listener_peer = listener_identity.public_hex();

    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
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

    // The listener still answers on its bound address, but its published
    // candidate is a UDP socket that reads nothing. The dialer's direct
    // punch must fail and fall back to the relay.
    let dead = UdpSocket::bind(loopback()).await.expect("a dead UDP port");
    let dead_addr = dead.local_addr().expect("the dead address");
    Rendezvous::new(
        listener_identity.clone(),
        vec![Candidate::new(
            CandidateKind::Udp,
            dead_addr.to_string(),
            now_ms(),
        )],
        REGISTRATION_TTL_MS,
    )
    .register(&broker)
    .await
    .expect("the dead candidate is registered");

    let dialer_identity = dialer_for(&listener_identity.public_bytes());
    let dialer_peer = dialer_identity.public_hex();
    let mut dialer = MeshSession::join(
        dialer_identity,
        config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");

    // The listener never calls `connect`: `serve` must meet the request the
    // dialer left at the broker.
    let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
        .await
        .expect("the served relay connect timed out")
        .expect("the served session meets the dialer on the relay");

    assert!(!channel.is_direct(), "there is no live direct candidate");
    assert_eq!(dialer.path(), PathState::Relayed);
    assert_eq!(channel.peer(), listener_identity.public_bytes());

    let seen = timeout(PATIENCE, seen_rx.recv())
        .await
        .expect("the relay handler was never called")
        .expect("the handler reports the dialer");
    assert_eq!(seen, dialer_peer);

    echo_once(&mut channel, 51).await;
    serve.abort();
    drop(dead);
}

#[tokio::test]
async fn a_served_session_serves_two_relayed_connects_in_a_row() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let listener_identity = Identity::generate();
    let listener_peer = listener_identity.public_hex();
    let listener_key = listener_identity.public_bytes();

    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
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

    let dead = UdpSocket::bind(loopback()).await.expect("a dead UDP port");
    let dead_addr = dead.local_addr().expect("the dead address");
    Rendezvous::new(
        listener_identity,
        vec![Candidate::new(
            CandidateKind::Udp,
            dead_addr.to_string(),
            now_ms(),
        )],
        REGISTRATION_TTL_MS,
    )
    .register(&broker)
    .await
    .expect("the dead candidate is registered");

    for id in [61, 62] {
        let dialer_identity = dialer_for(&listener_key);
        let dialer_peer = dialer_identity.public_hex();
        let mut dialer = MeshSession::join(
            dialer_identity,
            config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
        )
        .await
        .expect("the dialer joins");

        let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
            .await
            .unwrap_or_else(|_| panic!("the relay connect {id} timed out"))
            .unwrap_or_else(|error| panic!("the relay connect {id} failed: {error}"));
        assert!(!channel.is_direct());
        echo_once(&mut channel, id).await;
        assert_eq!(
            timeout(PATIENCE, seen_rx.recv())
                .await
                .expect("the relay handler was never called")
                .as_deref(),
            Some(dialer_peer.as_str()),
            "the serving loop must keep polling after the first relayed peer"
        );
    }

    serve.abort();
    drop(dead);
}

#[tokio::test]
async fn a_refused_relay_request_does_not_stop_the_serve_loop() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let listener_identity = Identity::generate();
    let listener_peer = listener_identity.public_hex();
    let listener_key = listener_identity.public_bytes();

    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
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

    // A request that names this session to itself: `for_peer` can never
    // pair a key with itself, so `serve` must refuse it and keep polling.
    let self_request = Rendezvous::new(listener_identity.clone(), Vec::new(), REGISTRATION_TTL_MS)
        .request(&broker, &listener_peer, "self-session", REQUEST_TTL_MS)
        .await
        .expect("the broker accepts a self-addressed request");
    assert_eq!(self_request.requester_id, listener_peer);

    let dead = UdpSocket::bind(loopback()).await.expect("a dead UDP port");
    let dead_addr = dead.local_addr().expect("the dead address");
    Rendezvous::new(
        listener_identity,
        vec![Candidate::new(
            CandidateKind::Udp,
            dead_addr.to_string(),
            now_ms(),
        )],
        REGISTRATION_TTL_MS,
    )
    .register(&broker)
    .await
    .expect("the dead candidate is registered");

    let dialer_identity = dialer_for(&listener_key);
    let dialer_peer = dialer_identity.public_hex();
    let mut dialer = MeshSession::join(
        dialer_identity,
        config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");
    let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
        .await
        .expect("the connect after a refused request timed out")
        .expect("the real peer is served after a refused request");
    assert!(!channel.is_direct());

    echo_once(&mut channel, 71).await;
    assert_eq!(
        timeout(PATIENCE, seen_rx.recv())
            .await
            .expect("the relay handler was never called")
            .as_deref(),
        Some(dialer_peer.as_str())
    );

    serve.abort();
    drop(dead);
}

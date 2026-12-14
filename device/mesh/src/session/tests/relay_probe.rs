use super::*;

/// The first relay that answers a probe is chosen; the second is never
/// connected.
#[tokio::test]
async fn the_first_reachable_relay_is_chosen_without_connecting_the_second() {
    let first = start_relay().await;
    let second_listener = TcpListener::bind(loopback())
        .await
        .expect("a loopback listener");
    let second = second_listener.local_addr().expect("the bound address");
    assert_eq!(choose_relay(&[first, second], 0).await, Some(first));
    assert!(
        timeout(Duration::from_millis(100), second_listener.accept())
            .await
            .is_err(),
        "the second relay must not be probed once the first answered"
    );
}

/// A dead first relay is skipped by the probe, so the note that follows
/// names the second one.
#[tokio::test]
async fn an_unreachable_first_relay_falls_to_the_second_before_the_note_is_left() {
    let dead = start_dead_relay().await;
    let live = start_relay().await;
    assert_eq!(choose_relay(&[dead, live], 0).await, Some(live));
}

/// A relay that answers the probe but refuses the pairing is left behind:
/// the cursor advances and the next connect starts from the next relay.
#[tokio::test]
async fn a_failed_pairing_rotates_the_next_connect() {
    let broker = start_broker().await;
    let live = start_relay().await;
    // A listener that accepts and immediately closes: the probe succeeds
    // (the TCP connect does), the pairing handshake does not.
    let refusing = TcpListener::bind(loopback())
        .await
        .expect("a loopback listener");
    let refusing_address = refusing.local_addr().expect("the bound address");
    tokio::spawn(async move {
        loop {
            if let Ok((stream, _)) = refusing.accept().await {
                drop(stream);
            }
        }
    });

    let target = Identity::generate();
    Rendezvous::new(target.clone(), Vec::new(), REGISTRATION_TTL_MS)
        .register(&broker)
        .await
        .expect("the target registers");

    let mut dialer = MeshSession::join(
        Identity::generate(),
        config_with_relays(&broker, vec![refusing_address, live], FALLBACK_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");

    let error = timeout(PATIENCE, dialer.connect(&target.public_hex(), now_ms()))
        .await
        .expect("the dead pairing hung")
        .expect_err("a relay that never pairs cannot open a channel");
    assert!(
        matches!(error, SessionError::Relay(_)),
        "expected a typed relay error, got {error:?}"
    );
    assert_eq!(
        dialer.relay_cursor(),
        1,
        "the pairing failure advances the cursor"
    );
    assert_eq!(dialer.choose_relay().await, Some(live));
}

#[tokio::test]
async fn no_relay_is_still_relay_unavailable() {
    let broker = start_broker().await;
    let target = Identity::generate();
    Rendezvous::new(target.clone(), Vec::new(), REGISTRATION_TTL_MS)
        .register(&broker)
        .await
        .expect("the target registers");
    let mut dialer = MeshSession::join(
        Identity::generate(),
        config(&broker, None, FALLBACK_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");
    let error = timeout(PATIENCE, dialer.connect(&target.public_hex(), now_ms()))
        .await
        .expect("the connect hung")
        .expect_err("no relay cannot produce a channel");
    assert!(
        matches!(error, SessionError::RelayUnavailable),
        "expected RelayUnavailable, got {error:?}"
    );
}

/// Two peers with the same relay set meet on the relay the note names,
/// even when the first configured relay is dead.
#[tokio::test]
async fn two_peers_meet_on_the_relay_named_in_the_note() {
    let broker = start_broker().await;
    let dead = start_dead_relay().await;
    let live = start_relay().await;
    let relays = vec![dead, live];
    let listener_identity = Identity::generate();
    let listener_peer = listener_identity.public_hex();

    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config_with_relays(&broker, relays.clone(), FALLBACK_TIMEOUT_MS),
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

    // A published candidate nobody answers: the direct punch must fail so
    // the path orders the relay.
    let dead_udp = UdpSocket::bind(loopback()).await.expect("a dead UDP port");
    Rendezvous::new(
        listener_identity.clone(),
        vec![Candidate::new(
            CandidateKind::Udp,
            dead_udp.local_addr().expect("the dead address").to_string(),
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
        config_with_relays(&broker, relays, FALLBACK_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");

    let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
        .await
        .expect("the relay connect timed out")
        .expect("the pair meets on the relay named in the note");
    assert!(!channel.is_direct(), "there is no live direct candidate");
    assert_eq!(dialer.path(), PathState::Relayed);

    let seen = timeout(PATIENCE, seen_rx.recv())
        .await
        .expect("the relay handler was never called")
        .expect("the handler reports the dialer");
    assert_eq!(seen, dialer_peer);
    echo_once(&mut channel, 52).await;
    serve.abort();
    drop(dead_udp);
}

#[tokio::test]
async fn a_revoked_requester_note_takes_no_slot() {
    // The same relayed pair as above, with a caller filter that refuses everyone: the note is
    // asked about at intake and dropped before it can take a serve slot or reach the handler.
    let broker = start_broker().await;
    let dead = start_dead_relay().await;
    let live = start_relay().await;
    let relays = vec![dead, live];
    let listener_identity = Identity::generate();
    let listener_peer = listener_identity.public_hex();
    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config_with_relays(&broker, relays.clone(), FALLBACK_TIMEOUT_MS),
        )
        .await
        .expect("the listener joins"),
    );
    let (seen_tx, mut seen_rx) = mpsc::unbounded_channel::<String>();
    let asked = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&asked);
    let filter: PeerFilter = Arc::new(move |_peer: &str| {
        counter.fetch_add(1, Ordering::SeqCst);
        false
    });
    let serve = {
        let listener = Arc::clone(&listener);
        tokio::spawn(async move {
            listener
                .serve_with_filter(HANDSHAKE_TIMEOUT, filter, move |peer_id, channel| {
                    let seen_tx = seen_tx.clone();
                    async move {
                        let _ = seen_tx.send(peer_id);
                        echo_frames(channel).await;
                    }
                })
                .await
        })
    };

    // A published candidate nobody answers: the direct punch must fail so the path orders
    // the relay and the note is what the poller reads.
    let dead_udp = UdpSocket::bind(loopback()).await.expect("a dead UDP port");
    Rendezvous::new(
        listener_identity.clone(),
        vec![Candidate::new(
            CandidateKind::Udp,
            dead_udp.local_addr().expect("the dead address").to_string(),
            now_ms(),
        )],
        REGISTRATION_TTL_MS,
    )
    .register(&broker)
    .await
    .expect("the dead candidate is registered");

    let dialer_identity = dialer_for(&listener_identity.public_bytes());
    let mut dialer = MeshSession::join(
        dialer_identity,
        config_with_relays(&broker, relays, FALLBACK_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");
    // The filtered note never pairs, so the dialer's connect does not succeed; the timeout
    // is the test's bound, not the session's patience.
    let _pending = timeout(
        Duration::from_secs(3),
        dialer.connect(&listener_peer, now_ms()),
    )
    .await;
    assert!(
        asked.load(Ordering::SeqCst) >= 1,
        "the filter was asked at note intake"
    );
    assert!(
        seen_rx.try_recv().is_err(),
        "the handler never ran for a refused requester"
    );
    serve.abort();
    drop(dead_udp);
}

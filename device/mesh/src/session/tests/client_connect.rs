use super::*;

/// A session that both serves and dials as a client, the shape both devices in a
/// group run: each side answers frames arriving on its endpoint and dials the
/// other's endpoint for its own requests.
struct Peer {
    handle: DialHandle,
    serve: JoinHandle<Result<(), SessionError>>,
}

async fn peer(identity: Identity, broker: &str) -> (Peer, SocketAddr, String) {
    let peer_id = identity.public_hex();
    let session = MeshSession::join(identity.clone(), config(broker, None, DIRECT_TIMEOUT_MS))
        .await
        .expect("the peer joins");
    let address = session.endpoint.local_addr().expect("the endpoint address");
    Rendezvous::new(
        identity,
        vec![Candidate::new(
            CandidateKind::Udp,
            address.to_string(),
            now_ms(),
        )],
        REGISTRATION_TTL_MS,
    )
    .register(broker)
    .await
    .expect("the peer registers its direct candidate");
    let half = session.serve_half();
    let serve = tokio::spawn(async move {
        half.serve(HANDSHAKE_TIMEOUT, |_peer, channel| echo_frames(channel))
            .await
    });
    (
        Peer {
            handle: DialHandle::new(session),
            serve,
        },
        address,
        peer_id,
    )
}

/// Two peers that dial each other at the same time as clients each reach the
/// other's serve half: neither channel is taken by a key-ordered accept and
/// crossed with the other caller's frames.
#[tokio::test]
async fn two_peers_dialling_each_other_as_clients_do_not_cross_channels() {
    let broker = start_broker().await;
    let (a, a_addr, a_peer) = peer(Identity::generate(), &broker).await;
    let (b, b_addr, b_peer) = peer(Identity::generate(), &broker).await;
    let a_key = Identity::public_from_hex(&a_peer).expect("a public key");
    let b_key = Identity::public_from_hex(&b_peer).expect("b public key");
    assert_ne!(a_addr, b_addr);

    let (to_b, to_a) = timeout(PATIENCE, async {
        tokio::join!(
            a.handle.connect_as_client(&b_peer, now_ms()),
            b.handle.connect_as_client(&a_peer, now_ms())
        )
    })
    .await
    .expect("both client dials resolve");
    let mut to_b = to_b.expect("a reaches b");
    let mut to_a = to_a.expect("b reaches a");
    assert_eq!(to_b.peer(), b_key);
    assert_eq!(to_a.peer(), a_key);

    // Each side sends a request on its own dial and must read back its own
    // echoed payload, not the other side's request.
    let (echo_b, echo_a) = timeout(PATIENCE, async {
        tokio::join!(echo_some(&mut to_b, 11), echo_some(&mut to_a, 22))
    })
    .await
    .expect("both echoes arrive");
    assert_eq!(
        echo_b,
        json!({"echo": "mesh", "binary": [0, 1, 2, 255], "id": 11})
    );
    assert_eq!(
        echo_a,
        json!({"echo": "mesh", "binary": [0, 1, 2, 255], "id": 22})
    );

    a.serve.abort();
    b.serve.abort();
}

async fn echo_some(channel: &mut Channel, id: u64) -> serde_json::Value {
    let request = Frame {
        kind: Kind::Req,
        id,
        payload: json!({"echo": "mesh", "binary": [0, 1, 2, 255], "id": id}),
    };
    channel
        .send_frame(&request)
        .await
        .expect("the request goes out");
    let response = timeout(PATIENCE, channel.recv_frame())
        .await
        .expect("the echo timed out")
        .expect("the echo arrives");
    assert_eq!(
        response.kind,
        Kind::Res,
        "a request was crossed with a response"
    );
    assert_eq!(response.id, id);
    response.payload
}

/// Consecutive client-dialled channels each carry one exchange; the completed
/// channels do not spend the path retry budget or wait out the backoff.
#[tokio::test]
async fn repeated_client_connects_do_not_spend_the_retry_budget() {
    let broker = start_broker().await;
    let (listener, _listener_addr, listener_peer) = peer(Identity::generate(), &broker).await;
    let dialer_identity = Identity::generate();
    let dialer = MeshSession::join(dialer_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
        .await
        .expect("the dialer joins");
    let dialer = DialHandle::new(dialer);

    let started = Instant::now();
    for id in 1..=8u64 {
        let mut channel = timeout(PATIENCE, dialer.connect_as_client(&listener_peer, now_ms()))
            .await
            .unwrap_or_else(|_| panic!("client connect {id} timed out"))
            .unwrap_or_else(|error| panic!("client connect {id} failed: {error}"));
        let echo = echo_some(&mut channel, id).await;
        assert_eq!(echo["id"], id);
        drop(channel);
    }
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "eight client connects must not wait out the retry backoff: {:?}",
        started.elapsed()
    );

    listener.serve.abort();
}

/// A host outage that spends the path budget does not make the host
/// unreachable for the rest of the member process: after the peer returns, the
/// next client dial starts a fresh path and reaches it.
#[tokio::test]
async fn an_exhausted_client_path_recovers_when_the_peer_returns() {
    let broker = start_broker().await;
    let listener_identity = Identity::generate();
    let listener_peer = listener_identity.public_hex();
    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config(&broker, None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the listener joins"),
    );
    let live = listener
        .endpoint
        .local_addr()
        .expect("the listener's bound address");
    let serve = spawn_serve(&listener, |_peer, channel| echo_frames(channel));

    // The host is registered with no direct candidate while its relay refuses
    // the connection: each client dial fails fast and closes a path.
    Rendezvous::new(listener_identity.clone(), Vec::new(), REGISTRATION_TTL_MS)
        .register(&broker)
        .await
        .expect("the listener registers without candidates");
    let refusing = TcpListener::bind(loopback())
        .await
        .expect("a loopback listener");
    let refusing_addr = refusing.local_addr().expect("the bound address");
    drop(refusing);
    let dialer = MeshSession::join(
        Identity::generate(),
        config_with_relays(&broker, vec![refusing_addr], DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");
    let dialer = DialHandle::new(dialer);

    for attempt in 1..=6u8 {
        let error = timeout(PATIENCE, dialer.connect_as_client(&listener_peer, now_ms()))
            .await
            .unwrap_or_else(|_| panic!("failed client connect {attempt} hung"))
            .expect_err("a host with no candidate and a refusing relay is unreachable");
        assert!(
            !matches!(error, SessionError::Exhausted),
            "attempt {attempt} must fail on the transport, not on a stale exhausted path: {error:?}"
        );
    }

    // The host returns with a live candidate; the next call must recover.
    Rendezvous::new(
        listener_identity.clone(),
        vec![Candidate::new(
            CandidateKind::Udp,
            live.to_string(),
            now_ms(),
        )],
        REGISTRATION_TTL_MS,
    )
    .register(&broker)
    .await
    .expect("the listener publishes its live candidate");
    let mut channel = timeout(PATIENCE, dialer.connect_as_client(&listener_peer, now_ms()))
        .await
        .expect("the recovery connect timed out")
        .expect("a client dial after an exhausted path reaches the returned host");
    let echo = echo_some(&mut channel, 7).await;
    assert_eq!(echo["id"], 7);

    serve.abort();
}

/// A signed route already names the target's candidates; a seeded client connect uses them
/// instead of asking the broker a second time (the 2.2.0 canary measured one route lookup and one
/// connect lookup per remote call, 2.3-3.2 s each).
#[tokio::test]
async fn a_seeded_client_connect_uses_the_signed_candidates_instead_of_the_broker() {
    let broker = start_broker().await;
    let listener_identity = Identity::generate();
    let listener_peer = listener_identity.public_hex();
    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config(&broker, None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the listener joins"),
    );
    let live = listener
        .endpoint
        .local_addr()
        .expect("the listener's bound address");
    // Replace the broker's answer with an address nobody listens on: any lookup from here names
    // a dead candidate, so only a seeded connect can reach the listener.
    Rendezvous::new(
        listener_identity,
        vec![Candidate::new(CandidateKind::Udp, "127.0.0.1:9", now_ms())],
        REGISTRATION_TTL_MS,
    )
    .register(&broker)
    .await
    .expect("the dead candidate registers");
    let serve = spawn_serve(&listener, |_peer, channel| echo_frames(channel));

    let mut dialer = MeshSession::join(
        Identity::generate(),
        config(&broker, None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");

    let mut channel = timeout(
        PATIENCE,
        dialer.connect_as_client_with_candidates(&listener_peer, now_ms(), vec![live]),
    )
    .await
    .expect("the seeded connect resolves")
    .expect("the signed candidate reaches the listener without a broker lookup");
    assert_eq!(echo_some(&mut channel, 21).await["id"], 21);
    drop(channel);

    // The broker's dead answer is what an unseeded connect would have used.
    let unseeded = timeout(PATIENCE, dialer.connect_as_client(&listener_peer, now_ms()))
        .await
        .expect("the unseeded connect resolves");
    assert!(unseeded.is_err(), "the broker's candidate is dead");

    serve.abort();
}

/// A client-only join (the hostless transport's outbound dial pool) publishes no registration and
/// leaves the device's served registration in place: the broker keeps naming the served endpoint
/// and a peer that looks the device up still reaches the serve half.
///
/// Regression: a second full `join` under the same identity used to replace the broker's entry
/// with the pool session's UDP port, which no serve loop answers on, so every peer lookup for that
/// device timed out after the first outbound call.
#[tokio::test]
async fn a_client_only_join_leaves_the_served_registration_answering() {
    let broker = start_broker().await;
    let device_identity = Identity::generate();
    let device_peer = device_identity.public_hex();
    let served = MeshSession::join(
        device_identity.clone(),
        config(&broker, None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the serving session joins");
    let served_addr = served
        .endpoint
        .local_addr()
        .expect("the served endpoint address");
    let served_half = served.serve_half();
    let serve = tokio::spawn(async move {
        served_half
            .serve(HANDSHAKE_TIMEOUT, |_peer, channel| echo_frames(channel))
            .await
    });

    // What the dial pool joins for one outbound call: same identity, its own endpoint, no
    // registration.
    let client_only = MeshSession::join_client(
        device_identity.clone(),
        config(&broker, None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the client-only session joins");
    let client_addr = client_only
        .endpoint
        .local_addr()
        .expect("the client endpoint address");
    assert_ne!(client_addr, served_addr);

    let lookup = Rendezvous::new(Identity::generate(), Vec::new(), REGISTRATION_TTL_MS)
        .with_timeout(Duration::from_millis(LOOKUP_TIMEOUT_MS));
    let candidates = lookup
        .lookup(&broker, &device_peer)
        .await
        .expect("the served registration is still published");
    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.addr == served_addr.to_string()),
        "the broker must still name the served endpoint {served_addr}: {candidates:?}"
    );
    assert!(
        !candidates
            .iter()
            .any(|candidate| candidate.addr == client_addr.to_string()),
        "the client-only session must not publish {client_addr}: {candidates:?}"
    );

    // A peer that looks the device up still reaches the serve half, not the pool endpoint.
    let dialer = MeshSession::join(
        Identity::generate(),
        config(&broker, None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");
    let dialer = DialHandle::new(dialer);
    let mut channel = timeout(PATIENCE, dialer.connect_as_client(&device_peer, now_ms()))
        .await
        .expect("the client dial resolves")
        .expect("the served endpoint answers");
    assert_eq!(echo_some(&mut channel, 31).await["id"], 31);
    drop(channel);
    drop(client_only);

    serve.abort();
}

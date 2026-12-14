use super::*;

/// **THE CAP IS TAKEN BEFORE THE HANDSHAKE AND HELD FOR THE SESSION'S LIFE.** A dialer that
/// connects and then says nothing still occupies a served slot; the next dialer is refused, and
/// the slot frees when that handler ends.
#[tokio::test]
async fn a_serve_loop_at_its_session_cap_refuses_a_new_peer() {
    let broker = start_broker().await;
    let (first_identity, listener_identity) = dialer_and_listener();
    let listener_peer = listener_identity.public_hex();
    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config(&broker, None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the listener joins"),
    );
    // The handler holds its slot for 300 ms: a slow dialer, deterministic, with no notification
    // race between the test and the runtime.
    let serve = spawn_serve_with_cap(
        &listener,
        |_peer_id, _channel| async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
        },
        1,
    );

    let mut first = MeshSession::join(first_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
        .await
        .expect("the first dialer joins");
    let _held = timeout(PATIENCE, first.connect(&listener_peer, now_ms()))
        .await
        .expect("the first connect timed out")
        .expect("the only slot is free");

    // A SECOND identity, so the refusal is about the slot and not about reusing a session.
    let mut second = MeshSession::join(
        Identity::generate(),
        config(&broker, None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the second dialer joins");
    let refused = timeout(PATIENCE, second.connect(&listener_peer, now_ms())).await;
    assert!(
        matches!(refused, Ok(Err(_))),
        "the cap must refuse the second session: {refused:?}"
    );

    // The slot is LIVE, not a permanent refusal: once the handler returns, a new QUIC connection
    // is admitted. This probes the CAP, not the path machinery: a raw endpoint connect completes
    // only if the serve loop took the freed permit (a refusal drops the incoming before the
    // handshake).
    tokio::time::sleep(Duration::from_millis(500)).await;
    let listener_addr = listener
        .endpoint
        .local_addr()
        .expect("the listener's bound address");
    let probe = MeshEndpoint::client(Identity::generate(), loopback()).expect("a probe endpoint");
    let connected = timeout(
        PATIENCE,
        probe.connect(listener_addr, Some(listener_identity.public_bytes())),
    )
    .await
    .expect("the probe timed out");
    assert!(
        connected.is_ok(),
        "the freed slot admits a new connection: {:?}",
        connected.err()
    );
    serve.abort();
}

#[tokio::test]
async fn a_stalled_connection_is_closed_at_the_deadline_and_the_next_connect_succeeds() {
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
    let listener_addr = listener
        .endpoint
        .local_addr()
        .expect("the listener's bound address");

    // A stranger completes the QUIC/TLS handshake and reads this
    // connection's challenge, then sends no hello. It holds both stream
    // halves open, so only the listener's deadline can end it.
    let stranger =
        MeshEndpoint::client(Identity::generate(), loopback()).expect("a stranger endpoint");
    let connection = timeout(
        PATIENCE,
        stranger.connect(listener_addr, Some(listener_key)),
    )
    .await
    .expect("the transport handshake timed out")
    .expect("the transport handshake completes");
    let (_send, mut recv) = timeout(HANDSHAKE_TIMEOUT, connection.accept_bi())
        .await
        .expect("the listener never opened its session stream")
        .expect("the listener opens the session stream");
    let _challenge = timeout(HANDSHAKE_TIMEOUT, frame::read(&mut recv))
        .await
        .expect("the listener's challenge timed out")
        .expect("the listener's challenge arrives");

    // The real dialer arrives while the stranger is still stalled. If the
    // accept loop waited on the stranger, this would not finish until the
    // deadline; it must finish well inside it.
    let mut dialer = MeshSession::join(
        dialer_identity.clone(),
        config(&broker, None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");
    let started = Instant::now();
    let mut channel = timeout(
        Duration::from_secs(2),
        dialer.connect(&listener_peer, now_ms()),
    )
    .await
    .expect("a stalled stranger must not block the next connection")
    .expect("the real peer gets a direct channel");
    assert!(channel.is_direct());
    assert!(
        started.elapsed() < HANDSHAKE_TIMEOUT,
        "the legitimate handshake took {:?}, which is not inside the listener's deadline",
        started.elapsed()
    );

    // The stranger is closed at that deadline rather than left hanging.
    let reason = timeout(
        HANDSHAKE_TIMEOUT + Duration::from_secs(2),
        connection.closed(),
    )
    .await
    .expect("the stalled connection was never closed");
    assert!(
        matches!(reason, quinn::ConnectionError::ApplicationClosed(_)),
        "the listener must close a stalled handshake with an application close, got {reason:?}"
    );

    echo_once(&mut channel, 21).await;
    serve.abort();
}

#[tokio::test]
async fn a_refused_hello_does_not_stop_serve() {
    let broker = start_broker().await;
    let (dialer_identity, listener_identity) = dialer_and_listener();
    let listener_peer = listener_identity.public_hex();
    let listener_key = listener_identity.public_bytes();
    let dialer_peer = dialer_identity.public_hex();

    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config(&broker, None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the listener joins"),
    );
    let serve = spawn_serve(&listener, |_peer_id, channel| echo_frames(channel));
    let listener_addr = listener
        .endpoint
        .local_addr()
        .expect("the listener's bound address");

    // The raw client names the real dialer but signs with another key, so
    // the pin resolves and the signature does not verify.
    let forger =
        MeshEndpoint::client(Identity::generate(), loopback()).expect("a forged-hello endpoint");
    let connection = timeout(PATIENCE, forger.connect(listener_addr, Some(listener_key)))
        .await
        .expect("the transport handshake timed out")
        .expect("the transport handshake completes");
    let (mut send, mut recv) = timeout(HANDSHAKE_TIMEOUT, connection.accept_bi())
        .await
        .expect("the listener never opened its session stream")
        .expect("the listener opens the session stream");
    let challenge_frame = timeout(HANDSHAKE_TIMEOUT, frame::read(&mut recv))
        .await
        .expect("the challenge timed out")
        .expect("the challenge arrives");
    let challenge = Challenge::from_frame(&challenge_frame).expect("a challenge frame");
    let binding = crate::endpoint::connection_binding(&connection)
        .expect("the live connection exports a binding");
    let forged = Hello::sign(
        &Identity::generate(),
        dialer_peer.as_str(),
        &challenge,
        &binding,
    );
    frame::write(&mut send, &forged.to_frame().expect("a hello frame"))
        .await
        .expect("the forged hello goes out");

    let reason = timeout(HANDSHAKE_TIMEOUT, connection.closed())
        .await
        .expect("the refused connection was never closed");
    assert!(
        matches!(reason, quinn::ConnectionError::ApplicationClosed(_)),
        "a bad hello must be closed, got {reason:?}"
    );

    // The refusal happened in one connection's task; the loop still serves.
    let mut dialer = MeshSession::join(
        dialer_identity.clone(),
        config(&broker, None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");
    let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
        .await
        .expect("the connect after a refused hello timed out")
        .expect("the real peer is served after a refused hello");
    assert!(channel.is_direct());
    echo_once(&mut channel, 22).await;

    serve.abort();
}

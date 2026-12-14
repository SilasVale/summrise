use super::*;

#[test]
fn the_punch_budget_is_split_equally_across_candidates_with_a_floor() {
    assert_eq!(candidate_slice_ms(4_000, 2), 2_000);
    assert_eq!(candidate_slice_ms(3_000, 2), 1_500);
    assert_eq!(
        candidate_slice_ms(2_000, 3),
        MIN_CANDIDATE_SLICE_MS,
        "no candidate gets less than the floor, even from a budget too small to divide"
    );
    assert_eq!(
        candidate_slice_ms(500, 1),
        MIN_CANDIDATE_SLICE_MS,
        "a short punch budget still gives a single candidate a real handshake window"
    );
}

#[tokio::test]
async fn a_served_session_accepts_a_connect_and_echoes() {
    let broker = start_broker().await;
    let (dialer_identity, listener_identity) = dialer_and_listener();
    let dialer_peer = dialer_identity.public_hex();
    let listener_peer = listener_identity.public_hex();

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

    let mut dialer = MeshSession::join(
        dialer_identity.clone(),
        config(&broker, None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");

    let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
        .await
        .expect("the connect timed out")
        .expect("the served session accepts the dialer");

    assert!(channel.is_direct());
    assert_eq!(channel.peer(), listener_identity.public_bytes());
    assert_eq!(dialer.path(), PathState::Direct);

    let seen = timeout(PATIENCE, seen_rx.recv())
        .await
        .expect("the handler was never called")
        .expect("the handler reports the peer");
    assert_eq!(
        seen, dialer_peer,
        "the handler gets the dialer's canonical hex id"
    );

    echo_once(&mut channel, 7).await;
    serve.abort();
}

/// The entry device must serve mesh and dial a target from one identity. A second session
/// with the same key is not a workaround: broker registration and the one-shot request inbox
/// are per peer id, so the two sessions would steal each other's connect notes. The serve
/// half is detached instead, and the session itself stays free to dial.
#[tokio::test]
async fn a_serving_session_can_dial_on_the_same_identity() {
    let broker = start_broker().await;
    let (dialer_identity, listener_identity) = dialer_and_listener();
    let listener_peer = listener_identity.public_hex();

    let mut dialer = MeshSession::join(dialer_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
        .await
        .expect("the dialer joins");
    // Detaching the serve half is what leaves the session free for `connect`.
    let dialer_half = dialer.serve_half();
    let dialer_serving = tokio::spawn(async move {
        dialer_half
            .serve(HANDSHAKE_TIMEOUT, |_peer, channel| async move {
                echo_frames(channel).await;
            })
            .await
    });

    let listener = Arc::new(
        MeshSession::join(listener_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
            .await
            .expect("the listener joins"),
    );
    let listener_serving = spawn_serve(&listener, |_peer, channel| async move {
        echo_frames(channel).await;
    });

    let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
        .await
        .expect("the connect timed out")
        .expect("a session whose serve half runs elsewhere still dials");
    assert!(channel.is_direct());
    echo_once(&mut channel, 7).await;

    dialer_serving.abort();
    listener_serving.abort();
}

/// The shared half of that split: many request handlers dial through one handle while the
/// serve half runs, and the handle serializes them over the session's one path.
#[tokio::test]
async fn a_dial_handle_dials_while_the_serve_half_runs() {
    let broker = start_broker().await;
    let (dialer_identity, listener_identity) = dialer_and_listener();
    let listener_peer = listener_identity.public_hex();

    let dialer = MeshSession::join(dialer_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
        .await
        .expect("the dialer joins");
    let dialer_half = dialer.serve_half();
    let dialer_serving = tokio::spawn(async move {
        dialer_half
            .serve(HANDSHAKE_TIMEOUT, |_peer, channel| async move {
                echo_frames(channel).await;
            })
            .await
    });
    let handle = DialHandle::new(dialer);

    let listener = Arc::new(
        MeshSession::join(listener_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
            .await
            .expect("the listener joins"),
    );
    let listener_serving = spawn_serve(&listener, |_peer, channel| async move {
        echo_frames(channel).await;
    });

    // Two handlers, one handle: the second dial waits for the first path, and both work.
    let first = {
        let handle = handle.clone();
        let peer = listener_peer.clone();
        tokio::spawn(async move { handle.dial(&peer, now_ms()).await })
    };
    let first = timeout(PATIENCE, first)
        .await
        .expect("the first dial task timed out")
        .expect("the first dial task joins")
        .expect("the first dial opens");
    let second = timeout(PATIENCE, handle.dial(&listener_peer, now_ms()))
        .await
        .expect("the second dial timed out")
        .expect("the second dial opens after the first");
    drop(first);
    drop(second);

    dialer_serving.abort();
    listener_serving.abort();
}

/// A ttl longer than the broker's maximum is clamped, not refused: the join succeeds and the
/// registration lives as long as the broker allows.
#[tokio::test]
async fn a_join_clamps_a_ttl_longer_than_the_broker_allows() {
    let broker = start_broker().await;
    let (identity, _) = dialer_and_listener();
    let session = MeshSession::join_with_ttl(
        identity,
        config(&broker, None, DIRECT_TIMEOUT_MS),
        crate::broker::MAX_REGISTRATION_TTL_MS + 60_000,
        1_000,
    )
    .await
    .expect("the broker must not refuse the clamped registration");
    drop(session);
}

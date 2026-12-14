use super::*;

/// Two identities with the direct roles decided: the higher key dials, the
/// lower key accepts.
pub(super) fn dialer_and_listener() -> (Identity, Identity) {
    loop {
        let first = Identity::generate();
        let second = Identity::generate();
        if first.public_bytes() > second.public_bytes() {
            return (first, second);
        }
    }
}

pub(super) fn frame(kind: Kind, id: u64) -> Frame {
    Frame {
        kind,
        id,
        payload: json!({"echo": "mesh", "binary": [0, 1, 2, 255]}),
    }
}

/// A peer whose key is higher than the listener's, so it is the QUIC dialer
/// in a `serve` + `connect` pair.
pub(super) fn dialer_for(listener: &PublicKey) -> Identity {
    loop {
        let identity = Identity::generate();
        if identity.public_bytes() > *listener {
            return identity;
        }
    }
}

/// Serve every frame back as a response until the peer disconnects.
pub(super) async fn echo_frames(mut channel: Channel) {
    while let Ok(frame) = channel.recv_frame().await {
        let response = Frame {
            kind: Kind::Res,
            id: frame.id,
            payload: frame.payload,
        };
        if channel.send_frame(&response).await.is_err() {
            return;
        }
    }
}

/// Run `serve` in its own task. The session is shared because `serve`
/// borrows it while the test drives `connect` on the other session.
pub(super) fn spawn_serve<H, Fut>(
    session: &Arc<MeshSession>,
    handler: H,
) -> JoinHandle<Result<(), SessionError>>
where
    H: Fn(String, Channel) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let session = Arc::clone(session);
    tokio::spawn(async move { session.serve(HANDSHAKE_TIMEOUT, handler).await })
}

/// The cap-taking twin of [`spawn_serve`]: a test that needs a small session cap.
pub(super) fn spawn_serve_with_cap<H, Fut>(
    session: &Arc<MeshSession>,
    handler: H,
    cap: usize,
) -> JoinHandle<Result<(), SessionError>>
where
    H: Fn(String, Channel) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let session = Arc::clone(session);
    tokio::spawn(async move {
        session
            .serve_with_cap(HANDSHAKE_TIMEOUT, handler, cap)
            .await
    })
}

/// Send one request over `channel` and check the echoed response.
pub(super) async fn echo_once(channel: &mut Channel, id: u64) {
    let request = frame(Kind::Req, id);
    channel
        .send_frame(&request)
        .await
        .expect("the request goes out");
    let response = timeout(PATIENCE, channel.recv_frame())
        .await
        .expect("the echo timed out")
        .expect("the echo arrives");
    assert_eq!(response.kind, Kind::Res);
    assert_eq!(response.id, id);
    assert_eq!(response.payload, request.payload);
}

//! The mounted route: viewer caps and the auth gate.

use super::*;

/// **THE NINTH VIEWER OF ONE FEED AND THE SEVENTEENTH OF THE PROCESS ARE REFUSED 503**, with
/// `Retry-After: 2`, and the refusal disturbs nobody already watching.
#[tokio::test]
async fn viewer_caps_refuse_and_never_kill_the_stream() {
    let door = test_support::auth_door();
    let cookie = door.live_cookie();
    let limits = RelayLimits::default();
    let terminal = door
        .state
        .feeds
        .get_or_create(terminal_key("dev1", "sess1"), limits);
    let mut held = Vec::new();
    for _ in 0..8 {
        held.push(
            terminal
                .subscribe(&door.state.viewer_caps)
                .expect("within the per-feed cap"),
        );
    }
    let answer = ask_terminal(&door, &cookie, "/terminal/dev1/sess1/stream").await;
    assert_eq!(answer.0, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer.1.as_deref(), Some("2"), "Retry-After");
    assert_eq!(answer.2["error"], "entry_stream_limit");
    assert_eq!(terminal.viewers(), 8, "the held viewers were not evicted");

    // Eight more elsewhere: sixteen process-wide, so a first viewer on another instance is
    // refused by the shared cap even though its own feed is empty.
    let other = door.state.feeds.get_or_create(FeedKey::OpsFrames, limits);
    for _ in 0..8 {
        held.push(
            other
                .subscribe(&door.state.viewer_caps)
                .expect("within the total cap"),
        );
    }
    let fresh = door
        .state
        .feeds
        .get_or_create(terminal_key("dev2", "sess2"), limits);
    let answer = ask_terminal(&door, &cookie, "/terminal/dev2/sess2/stream").await;
    assert_eq!(answer.0, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer.1.as_deref(), Some("2"), "Retry-After");
    assert_eq!(answer.2["error"], "entry_stream_limit");
    assert_eq!(fresh.viewers(), 0, "the refused viewer opened no stream");
    assert_eq!(door.state.viewer_caps.used(), 16);

    // The streams that were already open keep delivering: a chunk published after the
    // refusals still reaches a held viewer.
    terminal
        .publish(Arc::from(&b"event: output\ndata: {}\n\n"[..]))
        .expect("the feed is alive");
    let mut first = held.remove(0);
    assert!(matches!(
        first.next().await,
        Some(FeedEvent::Chunk(chunk)) if &chunk[..] == b"event: output\ndata: {}\n\n"
    ));
    drop(held);
}

/// **NO COOKIE IS THE CLOSED AUTH REFUSAL, NOT A 501, AND NOTHING TRAVELS UPSTREAM**; without
/// an auth state the mounted row keeps N5's 501.
#[tokio::test]
async fn no_cookie_refused_and_auth_none_stays_501() {
    let door = test_support::auth_door();
    for cookie in [None, Some("summrise_entry=not-an-assertion")] {
        let mut builder = Request::builder()
            .uri("/terminal/dev1/sess1/stream")
            .header("host", "localhost");
        if let Some(cookie) = cookie {
            builder = builder.header("cookie", cookie);
        }
        let answer = door
            .router()
            .oneshot(with_peer(builder.body(Body::empty()).expect("a request")))
            .await
            .expect("the router");
        assert_eq!(answer.status(), StatusCode::UNAUTHORIZED);
        let body = to_bytes(answer.into_body(), usize::MAX)
            .await
            .expect("the body");
        let body: Value = serde_json::from_slice(&body).expect("the closed body");
        assert_eq!(body["error"], "entry_auth_required");
        assert_eq!(body["route"], "terminal.stream");
    }
    assert_eq!(
        door.control.seen().len(),
        0,
        "a refused open never reaches upstream"
    );

    // auth=None is C3-2's door: the row answers the same closed 501 the placeholder did.
    let router = crate::entry::door::public_router(test_support::state());
    let answer = router
        .oneshot(with_peer(
            Request::builder()
                .uri("/terminal/dev1/sess1/stream")
                .header("host", "localhost")
                .body(Body::empty())
                .expect("a request"),
        ))
        .await
        .expect("the router");
    assert_eq!(answer.status(), StatusCode::NOT_IMPLEMENTED);
    let body = to_bytes(answer.into_body(), usize::MAX)
        .await
        .expect("the body");
    let body: Value = serde_json::from_slice(&body).expect("the closed body");
    assert_eq!(body["error"], "entry_not_routed");
    assert_eq!(body["route"], "terminal.stream");
}

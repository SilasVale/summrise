//! The feed registry: instance-key isolation, opener election, disconnect and reconnect.

use super::*;

/// **TWO SESSIONS NEVER CROSS STREAM.** Distinct instance keys get distinct feeds, and each
/// relay publishes only into its own.
#[tokio::test]
async fn two_sessions_never_cross_stream() {
    let registry = StreamRegistry::default();
    let one = registry.get_or_create(terminal_key("dev1", "sess1"), limits());
    let two = registry.get_or_create(terminal_key("dev1", "sess2"), limits());
    let three = registry.get_or_create(terminal_key("dev2", "sess1"), limits());
    assert!(!Arc::ptr_eq(&one, &two));
    assert!(!Arc::ptr_eq(&one, &three));
    assert!(!Arc::ptr_eq(&two, &three));

    let caps = Arc::new(ViewerCaps::new(4));
    let first = one.subscribe(&caps).expect("the first viewer");
    let second = two.subscribe(&caps).expect("the second viewer");
    let relay_one = Arc::clone(&one);
    let relay_two = Arc::clone(&two);
    let task_one = tokio::spawn(async move {
        let mut source = Scripted::chunks([&b"event: output\ndata: {\"data\":\"one\"}\n\n"[..]]);
        fanout(&relay_one, &mut source).await
    });
    let task_two = tokio::spawn(async move {
        let mut source = Scripted::chunks([&b"event: output\ndata: {\"data\":\"two\"}\n\n"[..]]);
        fanout(&relay_two, &mut source).await
    });
    assert_eq!(
        body_text(first).await,
        "event: output\ndata: {\"data\":\"one\"}\n\n"
    );
    assert_eq!(
        body_text(second).await,
        "event: output\ndata: {\"data\":\"two\"}\n\n"
    );
    assert_eq!(task_one.await.expect("relay one"), StreamEnd::UpstreamEnd);
    assert_eq!(task_two.await.expect("relay two"), StreamEnd::UpstreamEnd);
}

/// **A DISCONNECT RELEASES THE VIEWER AND ITS SLOT**, the relay sees the last viewer leave as
/// `ClientGone`, and the opener's cleanup removes the registry row exactly once.
#[tokio::test]
async fn disconnect_releases_and_cleans_once() {
    let registry = StreamRegistry::default();
    let key = terminal_key("dev1", "sess1");
    let feed = registry.get_or_create(key.clone(), limits());
    let caps = Arc::new(ViewerCaps::new(4));
    let viewer = feed.subscribe(&caps).expect("the first viewer");
    let relay_feed = Arc::clone(&feed);
    let task = tokio::spawn(async move {
        let mut source = Silent;
        fanout(&relay_feed, &mut source).await
    });
    drop(viewer);
    assert_eq!(
        task.await.expect("the relay task"),
        StreamEnd::ClientGone,
        "the last viewer leaving ends the relay"
    );
    assert_eq!(feed.viewers(), 0);
    assert_eq!(caps.used(), 0);
    assert!(feed.is_ended());
    assert!(
        registry.evict_if_same(&key, &feed),
        "the opener's cleanup removes its row"
    );
    assert!(
        !registry.evict_if_same(&key, &feed),
        "the cleanup runs exactly once"
    );
    let (replacement, opener) = registry.get_or_create_or_open(key, limits());
    assert!(opener, "a terminal row is replaced by a fresh opener");
    assert!(!Arc::ptr_eq(&replacement, &feed));
}

/// **TWO CONCURRENT FIRST VISITORS OPEN ONE UPSTREAM**: the registry hands both the same feed
/// and marks exactly one as the opener, until that feed is terminal.
#[test]
fn two_concurrent_openers_open_one_upstream() {
    let registry = StreamRegistry::default();
    let key = terminal_key("dev1", "sess1");
    let (first, opener_one) = registry.get_or_create_or_open(key.clone(), limits());
    let (second, opener_two) = registry.get_or_create_or_open(key.clone(), limits());
    assert!(opener_one);
    assert!(!opener_two, "the second visitor must not open upstream");
    assert!(Arc::ptr_eq(&first, &second));
    registry.finish_open(&key);
    let (third, opener_three) = registry.get_or_create_or_open(key.clone(), limits());
    assert!(!opener_three, "a live feed has no second opener");
    assert!(Arc::ptr_eq(&first, &third));
}

/// **A RECONNECT RESUMES ON A REPLACEMENT FEED, NOT A REPLAY OF THE OLD ONE** (R4): after the
/// last viewer leaves, the terminal feed is replaced exactly once and the reconnected viewer
/// sees only bytes published after it joined.
#[tokio::test]
async fn reconnect_cursor_replays_without_gap_or_repeat() {
    let registry = StreamRegistry::default();
    let key = terminal_key("dev1", "sess1");
    let caps = Arc::new(ViewerCaps::new(4));
    let first = registry.get_or_create(key.clone(), limits());
    let mut viewer = first.subscribe(&caps).expect("the first viewer");
    first
        .publish(Arc::from(
            &b"event: output\ndata: {\"data\":\"a\",\"cursor\":1}\n\n"[..],
        ))
        .expect("a live feed");
    assert!(matches!(viewer.next().await, Some(FeedEvent::Chunk(_))));
    let relay_feed = Arc::clone(&first);
    let task = tokio::spawn(async move {
        let mut source = Silent;
        fanout(&relay_feed, &mut source).await
    });
    drop(viewer);
    assert_eq!(task.await.expect("the relay"), StreamEnd::ClientGone);
    assert!(registry.evict_if_same(&key, &first));

    // The browser reconnects at its cursor: a fresh feed is opened, and only new bytes follow.
    let (second, opener) = registry.get_or_create_or_open(key, limits());
    assert!(opener);
    assert!(!Arc::ptr_eq(&second, &first));
    let mut viewer = second.subscribe(&caps).expect("the reconnected viewer");
    second
        .publish(Arc::from(
            &b"event: output\ndata: {\"data\":\"b\",\"cursor\":2}\n\n"[..],
        ))
        .expect("a live feed");
    match viewer.next().await {
        Some(FeedEvent::Chunk(chunk)) => assert_eq!(
            &chunk[..],
            b"event: output\ndata: {\"data\":\"b\",\"cursor\":2}\n\n"
        ),
        other => panic!("unexpected event {other:?}"),
    }
    second.end(StreamEnd::UpstreamEnd);
    assert_eq!(
        viewer.next().await,
        Some(FeedEvent::End(StreamEnd::UpstreamEnd))
    );
    assert_eq!(viewer.next().await, None);
}

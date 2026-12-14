//! The fanout relay: verbatim upstream blocks and the entry's synthesized endings.

use super::*;

/// **UPSTREAM BLOCKS ARE RELAYED VERBATIM AND THE TERMINAL EVENT STAYS ONCE.** The upstream's
/// own `end` block is the one ending; the feed's terminal event writes no second frame.
#[tokio::test]
async fn three_events_then_one_terminal() {
    // The default queue holds all three blocks, so none is dropped before the viewer reads.
    let feed = Feed::new(RelayLimits::default());
    let caps = Arc::new(ViewerCaps::new(4));
    let viewer = feed.subscribe(&caps).expect("the first viewer");
    let relay_feed = Arc::clone(&feed);
    let task = tokio::spawn(async move {
        let mut source = Scripted::chunks([
            &b"event: output\ndata: {\"data\":\"a\",\"cursor\":1}\n\n"[..],
            &b"event: output\ndata: {\"data\":\"b\",\"cursor\":2}\n\n"[..],
            &b"event: end\ndata: {\"cursor\":2,\"exit_code\":0,\"signal\":null}\n\n"[..],
        ]);
        fanout(&relay_feed, &mut source).await
    });
    let text = body_text(viewer).await;
    assert_eq!(task.await.expect("the relay task"), StreamEnd::UpstreamEnd);
    assert_eq!(
        text,
        concat!(
            "event: output\ndata: {\"data\":\"a\",\"cursor\":1}\n\n",
            "event: output\ndata: {\"data\":\"b\",\"cursor\":2}\n\n",
            "event: end\ndata: {\"cursor\":2,\"exit_code\":0,\"signal\":null}\n\n",
        )
    );
    assert_eq!(text.matches("event: end").count(), 1);
    assert_eq!(text.matches("event: fault").count(), 0);
}

/// **A RELAYED FAULT IS NOT DOUBLED, AND A FAILING UPSTREAM ENDS WITH ONE CLOSED FAULT.**
#[tokio::test]
async fn fault_and_synthesized_ends_exactly_once() {
    // (a) The upstream's fault block is relayed once; the clean end after it adds nothing.
    let feed = Feed::new(limits());
    let caps = Arc::new(ViewerCaps::new(4));
    let viewer = feed.subscribe(&caps).expect("the first viewer");
    let relay_feed = Arc::clone(&feed);
    let task = tokio::spawn(async move {
        let mut source = Scripted::chunks([
            &b"event: fault\ndata: {\"sentence\":\"no such device\",\"status\":404}\n\n"[..],
        ]);
        fanout(&relay_feed, &mut source).await
    });
    let text = body_text(viewer).await;
    assert_eq!(task.await.expect("the relay task"), StreamEnd::UpstreamEnd);
    assert_eq!(
        text,
        "event: fault\ndata: {\"sentence\":\"no such device\",\"status\":404}\n\n"
    );
    assert_eq!(text.matches("event: fault").count(), 1);

    // (b) A failing source with no terminal block gets exactly one synthesized fault.
    let feed = Feed::new(limits());
    let viewer = feed.subscribe(&caps).expect("the first viewer");
    let relay_feed = Arc::clone(&feed);
    let task = tokio::spawn(async move {
        let mut source = Scripted::fails();
        fanout(&relay_feed, &mut source).await
    });
    let text = body_text(viewer).await;
    assert_eq!(
        task.await.expect("the relay task"),
        StreamEnd::UpstreamError
    );
    assert_eq!(
        text,
        "event: fault\ndata: {\"sentence\":\"entry_upstream_unavailable\",\"status\":502}\n\n"
    );

    // (c) A clean end with no upstream terminal block writes nothing (registered: U-C36-6 A
    // cannot tell whether a terminal block was relayed; the page reconnects at its cursor).
    let feed = Feed::new(limits());
    let viewer = feed.subscribe(&caps).expect("the first viewer");
    let relay_feed = Arc::clone(&feed);
    let task = tokio::spawn(async move {
        let mut source = Scripted::chunks([]);
        fanout(&relay_feed, &mut source).await
    });
    assert_eq!(body_text(viewer).await, "");
    assert_eq!(task.await.expect("the relay task"), StreamEnd::UpstreamEnd);
}

/// **IDLE AND BUDGET ENDINGS CARRY THEIR CLOSED CODES.**
#[tokio::test]
async fn idle_and_budget_end_with_their_closed_codes() {
    let idle_limits = RelayLimits {
        idle: Duration::from_millis(10),
        ..limits()
    };
    let feed = Feed::new(idle_limits);
    let caps = Arc::new(ViewerCaps::new(4));
    let viewer = feed.subscribe(&caps).expect("the first viewer");
    let relay_feed = Arc::clone(&feed);
    let task = tokio::spawn(async move {
        let mut source = Silent;
        fanout(&relay_feed, &mut source).await
    });
    let text = body_text(viewer).await;
    assert_eq!(task.await.expect("the relay task"), StreamEnd::Idle);
    assert_eq!(
        text,
        "event: fault\ndata: {\"sentence\":\"entry_upstream_timeout\",\"status\":504}\n\n"
    );

    let budget_limits = RelayLimits {
        max_frame: 4,
        ..limits()
    };
    let feed = Feed::new(budget_limits);
    let viewer = feed.subscribe(&caps).expect("the first viewer");
    let relay_feed = Arc::clone(&feed);
    let task = tokio::spawn(async move {
        let mut source = Scripted::chunks([&b"over the frame cap"[..]]);
        fanout(&relay_feed, &mut source).await
    });
    let text = body_text(viewer).await;
    assert_eq!(task.await.expect("the relay task"), StreamEnd::Budget);
    assert_eq!(
        text,
        "event: fault\ndata: {\"sentence\":\"entry_stream_limit\",\"status\":503}\n\n"
    );
}

use super::*;
use std::collections::VecDeque;
use std::future::pending;
use std::sync::atomic::AtomicBool;

fn limits() -> RelayLimits {
    RelayLimits {
        max_frame: 1024,
        feed_budget: 4096,
        viewer_slots: 2,
        viewers_per_feed: 2,
        idle: Duration::from_secs(60),
    }
}

fn caps(limit: usize) -> Arc<ViewerCaps> {
    Arc::new(ViewerCaps::new(limit))
}

/// The feed's invariant: its byte count is the sum of its viewers' unread bytes, and it
/// never exceeds the budget.
fn assert_accounting(feed: &Feed) {
    // Read under the lock, assert outside it: a failed assertion must not poison the
    // mutex (the viewers' drops would then panic too and abort the whole test binary).
    let (bytes, sum) = {
        let inner = feed.inner.lock().unwrap();
        (
            inner.bytes,
            inner
                .viewers
                .iter()
                .map(|viewer| viewer.bytes)
                .sum::<usize>(),
        )
    };
    assert_eq!(
        bytes, sum,
        "the feed's bytes must equal the sum of its viewers' unread bytes"
    );
    assert!(
        bytes <= feed.limits.feed_budget,
        "the feed's bytes must stay within its budget"
    );
}

/// An upstream scripted by the test: chunks, then an error or a clean end.
struct ScriptedSource {
    chunks: VecDeque<Result<Arc<[u8]>, ()>>,
    end: Option<StreamEnd>,
}

impl ScriptedSource {
    fn chunks(chunks: impl IntoIterator<Item = &'static [u8]>) -> ScriptedSource {
        ScriptedSource {
            chunks: chunks
                .into_iter()
                .map(|chunk| Ok(Arc::from(chunk)))
                .collect(),
            end: Some(StreamEnd::UpstreamEnd),
        }
    }

    fn fails() -> ScriptedSource {
        ScriptedSource {
            chunks: VecDeque::new(),
            end: None,
        }
    }
}

impl StreamSource for ScriptedSource {
    async fn next_chunk(&mut self) -> Option<Result<Arc<[u8]>, ()>> {
        match self.chunks.pop_front() {
            Some(chunk) => Some(chunk),
            None => match self.end.take() {
                Some(_) => None,
                None => Some(Err(())),
            },
        }
    }
}

/// An upstream that never answers: the idle and client-gone tests need one.
struct SilentSource;

impl StreamSource for SilentSource {
    async fn next_chunk(&mut self) -> Option<Result<Arc<[u8]>, ()>> {
        pending().await
    }
}

/// Drain a viewer until its terminal event.
async fn drain(viewer: &mut Viewer) -> Vec<FeedEvent> {
    let mut events = Vec::new();
    while let Some(event) = viewer.next().await {
        let terminal = matches!(event, FeedEvent::End(_));
        events.push(event);
        if terminal {
            break;
        }
    }
    events
}

#[tokio::test]
async fn an_sse_stream_relays_chunks_in_order_and_ends_once() {
    // All three chunks queue unread before the drain below, so this feed's slots must
    // hold them; the lag path itself is covered by `a_slow_browser_drops_only_its_own_messages`.
    let feed = Feed::new(RelayLimits {
        viewer_slots: 64,
        ..limits()
    });
    let caps = caps(16);
    let mut viewer = feed.subscribe(&caps).expect("a viewer fits");

    let mut source = ScriptedSource::chunks([b"one".as_slice(), b"two", b"three"]);
    assert_eq!(fanout(&feed, &mut source).await, StreamEnd::UpstreamEnd);

    let events = drain(&mut viewer).await;
    assert_eq!(
        events,
        vec![
            FeedEvent::Chunk(Arc::from(b"one".as_slice())),
            FeedEvent::Chunk(Arc::from(b"two".as_slice())),
            FeedEvent::Chunk(Arc::from(b"three".as_slice())),
            FeedEvent::End(StreamEnd::UpstreamEnd),
        ]
    );
    // Exactly one terminal event: nothing follows it.
    assert_eq!(viewer.next().await, None);
}

#[tokio::test]
async fn a_browser_disconnect_unsubscribes_upstream() {
    let feed = Feed::new(limits());
    let caps = caps(16);
    let viewer = feed.subscribe(&caps).expect("a viewer fits");
    assert_eq!(feed.viewers(), 1);
    drop(viewer);
    assert_eq!(feed.viewers(), 0);
    assert_eq!(caps.used(), 0, "the slot is released with the viewer");

    // The upstream never answers; only the last viewer going can end the relay.
    let mut source = SilentSource;
    assert_eq!(fanout(&feed, &mut source).await, StreamEnd::ClientGone);
}

#[tokio::test]
async fn a_slow_browser_drops_only_its_own_messages() {
    let feed = Feed::new(limits());
    let caps = caps(16);
    let mut fast = feed.subscribe(&caps).expect("a viewer fits");
    let mut slow = feed.subscribe(&caps).expect("a viewer fits");

    feed.publish(Arc::from(b"one".as_slice())).unwrap();
    assert_eq!(
        fast.next().await,
        Some(FeedEvent::Chunk(Arc::from(b"one".as_slice())))
    );
    feed.publish(Arc::from(b"two".as_slice())).unwrap();
    assert_eq!(
        fast.next().await,
        Some(FeedEvent::Chunk(Arc::from(b"two".as_slice())))
    );
    // The slow viewer has not read anything: its third row evicts its oldest.
    feed.publish(Arc::from(b"three".as_slice())).unwrap();

    assert_eq!(slow.next().await, Some(FeedEvent::Lagged(1)));
    assert_eq!(
        slow.next().await,
        Some(FeedEvent::Chunk(Arc::from(b"two".as_slice())))
    );
    assert_eq!(
        slow.next().await,
        Some(FeedEvent::Chunk(Arc::from(b"three".as_slice())))
    );
    // The fast viewer is unaffected: the feed never dropped its rows.
    assert_eq!(
        fast.next().await,
        Some(FeedEvent::Chunk(Arc::from(b"three".as_slice())))
    );
}

#[tokio::test]
async fn an_upstream_stream_error_becomes_one_terminal_event_not_a_silent_close() {
    let feed = Feed::new(limits());
    let caps = caps(16);
    let mut viewer = feed.subscribe(&caps).expect("a viewer fits");

    let mut source = ScriptedSource::fails();
    assert_eq!(fanout(&feed, &mut source).await, StreamEnd::UpstreamError);
    assert_eq!(
        drain(&mut viewer).await,
        vec![FeedEvent::End(StreamEnd::UpstreamError)]
    );
}

#[tokio::test]
async fn the_feed_budget_drops_the_slowest_viewer_not_the_feed() {
    let feed = Feed::new(RelayLimits {
        feed_budget: 100,
        ..limits()
    });
    let caps = caps(16);
    // Subscription order breaks the largest-queue tie: the slow viewer subscribes
    // last, so the budget ring picks it first.
    let mut fast = feed.subscribe(&caps).expect("a viewer fits");
    let mut slow = feed.subscribe(&caps).expect("a viewer fits");

    // p1: 0 + 40*2 = 80 <= 100, queued for both; fast reads its copy: 80 -> 40.
    feed.publish(Arc::from([1u8; 40].as_slice())).unwrap();
    assert_accounting(&feed);
    assert_eq!(fast.next().await.map(|event| event.bytes()), Some(40));

    // p2: 40 + 80 > 100, so the ring drops slow's p1 (40 -> 0) before queueing: 80
    // again; fast reads its copy: 40.
    feed.publish(Arc::from([2u8; 40].as_slice())).unwrap();
    assert_accounting(&feed);
    assert_eq!(fast.next().await.map(|event| event.bytes()), Some(40));

    // p3: 40 + 80 > 100 again, so the ring drops slow's p2 and then queues: 80 <= 100.
    // Slow has now lost two rows to the budget ring (slot eviction never fired).
    feed.publish(Arc::from([3u8; 40].as_slice())).unwrap();
    assert_accounting(&feed);
    assert_eq!(slow.next().await, Some(FeedEvent::Lagged(2)));

    // A chunk no queue can make room for is the one case that ends the feed.
    assert_eq!(
        feed.publish(Arc::from([4u8; 200].as_slice())),
        Err(StreamEnd::Budget)
    );
    assert_accounting(&feed);
}

#[tokio::test]
async fn an_idle_feed_closes_after_the_timeout() {
    let feed = Feed::new(RelayLimits {
        idle: Duration::from_millis(50),
        ..limits()
    });
    let caps = caps(16);
    let mut viewer = feed.subscribe(&caps).expect("a viewer fits");

    let mut source = SilentSource;
    assert_eq!(fanout(&feed, &mut source).await, StreamEnd::Idle);
    assert_eq!(
        drain(&mut viewer).await,
        vec![FeedEvent::End(StreamEnd::Idle)]
    );
}

#[tokio::test]
async fn the_viewer_cap_is_enforced_per_feed_and_in_total() {
    let caps = caps(3);
    let first = Feed::new(limits());
    let second = Feed::new(limits());

    let a = first.subscribe(&caps).expect("the first viewer fits");
    let b = first.subscribe(&caps).expect("the second viewer fits");
    assert!(
        first.subscribe(&caps).is_none(),
        "the feed's own cap is two"
    );
    let c = second
        .subscribe(&caps)
        .expect("the process cap still has room");
    assert!(
        second.subscribe(&caps).is_none(),
        "the process cap is three"
    );
    assert_eq!(caps.used(), 3);

    drop(a);
    assert_eq!(caps.used(), 2);
    assert!(
        second.subscribe(&caps).is_some(),
        "a dropped viewer frees a slot"
    );
    drop((b, c));
}

#[tokio::test]
async fn a_drained_feed_keeps_its_budget_for_the_next_chunk() {
    // Bytes a viewer has already read no longer queue against the feed: draining the
    // only viewer must not leave the budget spent, or a healthy feed would end itself
    // with `Budget` after a few chunks.
    let feed = Feed::new(RelayLimits {
        feed_budget: 100,
        viewer_slots: 64,
        ..limits()
    });
    let caps = caps(16);
    let mut viewer = feed.subscribe(&caps).expect("a viewer fits");

    for value in [1u8, 2, 3, 4, 5] {
        feed.publish(Arc::from([value; 40].as_slice()))
            .expect("a drained queue has room for the next chunk");
        assert_eq!(
            viewer.next().await,
            Some(FeedEvent::Chunk(Arc::from([value; 40].as_slice())))
        );
    }
}

#[test]
fn the_page_reconnect_forwards_the_upstream_cursor() {
    // The browser's Last-Event-ID is the upstream's cursor, forwarded verbatim: the
    // entry never invents one, and a first connect sends none at all.
    assert_eq!(
        upstream_cursor(Some("events-4096")),
        Some("events-4096".to_owned())
    );
    assert_eq!(upstream_cursor(None), None);
}

/// The feed's byte count, read without leaving a guard to poison on a failed assert.
fn feed_bytes(feed: &Feed) -> usize {
    feed.inner.lock().unwrap().bytes
}

#[tokio::test]
async fn a_multi_viewer_feed_does_not_release_budget_on_first_read() {
    let feed = Feed::new(RelayLimits {
        feed_budget: 100,
        viewer_slots: 64,
        ..limits()
    });
    let caps = caps(16);
    let mut a = feed.subscribe(&caps).expect("a viewer fits");
    let mut b = feed.subscribe(&caps).expect("a viewer fits");

    // p1: 0 + 40*2 = 80 <= 100; A reads its copy: 80 -> 40.
    feed.publish(Arc::from([1u8; 40].as_slice())).unwrap();
    assert_accounting(&feed);
    assert_eq!(a.next().await.map(|event| event.bytes()), Some(40));
    assert_accounting(&feed);

    // p2: 40 + 80 > 100, so the ring drops B's p1 before queueing: 80 again.
    feed.publish(Arc::from([2u8; 40].as_slice())).unwrap();
    assert_accounting(&feed);

    // p3: 80 + 80 > 100, so the ring drops B's p2 and then A's p2 before queueing:
    // 80 <= 100.
    feed.publish(Arc::from([3u8; 40].as_slice())).unwrap();
    assert_accounting(&feed);
    assert_eq!(feed_bytes(&feed), 80);

    // B lost two rows to the budget ring, A one.
    assert_eq!(b.next().await, Some(FeedEvent::Lagged(2)));
    assert_eq!(
        b.next().await,
        Some(FeedEvent::Chunk(Arc::from([3u8; 40].as_slice())))
    );
    assert_eq!(a.next().await, Some(FeedEvent::Lagged(1)));
    assert_eq!(
        a.next().await,
        Some(FeedEvent::Chunk(Arc::from([3u8; 40].as_slice())))
    );
    assert_accounting(&feed);
    assert_eq!(feed_bytes(&feed), 0);
}

#[tokio::test]
async fn dropping_a_viewer_returns_its_unread_bytes() {
    let feed = Feed::new(RelayLimits {
        feed_budget: 1000,
        viewer_slots: 64,
        ..limits()
    });
    let caps = caps(16);
    let mut a = feed.subscribe(&caps).expect("a viewer fits");
    let mut b = feed.subscribe(&caps).expect("a viewer fits");

    feed.publish(Arc::from([1u8; 40].as_slice())).unwrap();
    feed.publish(Arc::from([2u8; 40].as_slice())).unwrap();
    // B reads one copy first, so a single feed-wide count no longer matches the sum of
    // the viewers' unread bytes: only an honest release can restore it.
    assert_eq!(b.next().await.map(|event| event.bytes()), Some(40));

    drop(b);
    // B held one unread row when it went away; only A's two queued rows remain.
    assert_eq!(feed_bytes(&feed), 80);
    assert_accounting(&feed);

    feed.publish(Arc::from([3u8; 40].as_slice())).unwrap();
    assert_accounting(&feed);
    assert_eq!(a.next().await.map(|event| event.bytes()), Some(40));
    assert_accounting(&feed);
}

#[tokio::test]
async fn publishing_without_viewers_queues_nothing() {
    let feed = Feed::new(RelayLimits {
        feed_budget: 100,
        ..limits()
    });
    let caps = caps(16);
    for value in [1u8, 2, 3] {
        feed.publish(Arc::from([value; 40].as_slice())).unwrap();
        assert_accounting(&feed);
    }
    assert_eq!(feed_bytes(&feed), 0);

    // No viewer means no copy to hold, so a chunk that would exceed the budget is
    // dropped silently; one over the frame ceiling is still refused.
    assert_eq!(feed.publish(Arc::from([4u8; 200].as_slice())), Ok(()));
    assert_accounting(&feed);
    assert_eq!(
        feed.publish(Arc::from([5u8; 2048].as_slice())),
        Err(StreamEnd::Budget)
    );

    let mut viewer = feed.subscribe(&caps).expect("a viewer fits");
    feed.publish(Arc::from([6u8; 40].as_slice())).unwrap();
    assert_eq!(
        viewer.next().await,
        Some(FeedEvent::Chunk(Arc::from([6u8; 40].as_slice())))
    );
}

#[tokio::test]
async fn slot_eviction_returns_bytes_to_the_feed() {
    let feed = Feed::new(RelayLimits {
        feed_budget: 4096,
        viewer_slots: 1,
        ..limits()
    });
    let caps = caps(16);
    let mut a = feed.subscribe(&caps).expect("a viewer fits");
    let _b = feed.subscribe(&caps).expect("a viewer fits");

    // One slot each: every publish evicts both viewers' previous row, and the feed must
    // take those evicted bytes back out of its own count. Two publishes happen to
    // balance even without that (one add equals both viewers' one row), so the third
    // is what exposes the leak.
    for value in [1u8, 2, 3] {
        feed.publish(Arc::from([value; 40].as_slice())).unwrap();
        assert_accounting(&feed);
    }
    assert_eq!(feed_bytes(&feed), 80);

    assert_eq!(a.next().await, Some(FeedEvent::Lagged(2)));
    assert_eq!(
        a.next().await,
        Some(FeedEvent::Chunk(Arc::from([3u8; 40].as_slice())))
    );
}

#[tokio::test]
async fn ending_a_feed_returns_bytes_evicted_by_the_terminal_push() {
    let feed = Feed::new(RelayLimits {
        feed_budget: 4096,
        viewer_slots: 1,
        ..limits()
    });
    let caps = caps(16);
    let mut a = feed.subscribe(&caps).expect("a viewer fits");
    let mut b = feed.subscribe(&caps).expect("a viewer fits");

    feed.publish(Arc::from([1u8; 40].as_slice())).unwrap();
    assert_accounting(&feed);

    // The End push evicts each viewer's unread chunk (one slot): those bytes must leave
    // the feed's count too, even though the End event itself is empty.
    feed.end(StreamEnd::UpstreamEnd);
    assert_accounting(&feed);
    assert_eq!(feed_bytes(&feed), 0);

    // The eviction is delivered as one lag marker before the terminal row.
    assert_eq!(a.next().await, Some(FeedEvent::Lagged(1)));
    assert_eq!(a.next().await, Some(FeedEvent::End(StreamEnd::UpstreamEnd)));
    assert_eq!(b.next().await, Some(FeedEvent::Lagged(1)));
    assert_eq!(b.next().await, Some(FeedEvent::End(StreamEnd::UpstreamEnd)));
}

#[tokio::test]
async fn every_operation_keeps_the_feed_bytes_equal_to_the_viewer_sum() {
    let feed = Feed::new(RelayLimits {
        feed_budget: 100,
        viewer_slots: 2,
        viewers_per_feed: 3,
        ..limits()
    });
    let caps = caps(16);
    let mut a = feed.subscribe(&caps).expect("a viewer fits");
    let b = feed.subscribe(&caps).expect("a viewer fits");
    assert_accounting(&feed);

    feed.publish(Arc::from([1u8; 10].as_slice())).unwrap();
    assert_accounting(&feed);
    assert_eq!(a.next().await.map(|event| event.bytes()), Some(10));

    feed.publish(Arc::from([2u8; 10].as_slice())).unwrap();
    assert_accounting(&feed);
    feed.publish(Arc::from([3u8; 10].as_slice())).unwrap();
    assert_accounting(&feed);

    drop(b);
    assert_accounting(&feed);

    feed.publish(Arc::from([4u8; 10].as_slice())).unwrap();
    assert_accounting(&feed);
    // A's queue was full, so this read starts with the lag marker.
    assert_eq!(a.next().await, Some(FeedEvent::Lagged(1)));
    assert_eq!(a.next().await.map(|event| event.bytes()), Some(10));
    assert_accounting(&feed);

    feed.end(StreamEnd::UpstreamEnd);
    assert_accounting(&feed);
    let events = drain(&mut a).await;
    assert_eq!(events.last(), Some(&FeedEvent::End(StreamEnd::UpstreamEnd)));
    assert_accounting(&feed);

    drop(a);
    assert_accounting(&feed);
    assert_eq!(feed_bytes(&feed), 0);
    assert_eq!(feed.viewers(), 0);
}

#[tokio::test]
async fn ending_twice_delivers_one_terminal_event() {
    let feed = Feed::new(RelayLimits {
        viewer_slots: 64,
        ..limits()
    });
    let caps = caps(16);
    let mut viewer = feed.subscribe(&caps).expect("a viewer fits");

    feed.publish(Arc::from([1u8; 40].as_slice())).unwrap();
    feed.end(StreamEnd::UpstreamEnd);
    feed.end(StreamEnd::Idle);
    assert_accounting(&feed);

    assert_eq!(
        drain(&mut viewer).await,
        vec![
            FeedEvent::Chunk(Arc::from([1u8; 40].as_slice())),
            FeedEvent::End(StreamEnd::UpstreamEnd),
        ]
    );
    assert_eq!(viewer.next().await, None);
    assert_accounting(&feed);
}

#[tokio::test]
async fn a_new_feed_is_not_ended() {
    let feed = Feed::new(limits());
    assert!(!feed.is_ended());

    let caps = caps(16);
    let _viewer = feed.subscribe(&caps).expect("a viewer fits");
    assert_eq!(feed.viewers(), 1);
    assert!(!feed.is_ended(), "a live feed with a viewer is not ended");
}

#[tokio::test]
async fn an_ended_feed_reports_ended_and_refuses_subscribers() {
    let feed = Feed::new(RelayLimits {
        viewer_slots: 64,
        ..limits()
    });
    let caps = caps(16);
    let mut viewer = feed.subscribe(&caps).expect("a viewer fits");

    feed.end(StreamEnd::UpstreamEnd);
    assert!(feed.is_ended());
    assert!(
        feed.subscribe(&caps).is_none(),
        "a terminal feed takes no viewer"
    );

    // First end wins: a second end changes neither the probe nor the viewer's events.
    feed.end(StreamEnd::Budget);
    assert!(feed.is_ended());
    assert_eq!(
        drain(&mut viewer).await,
        vec![FeedEvent::End(StreamEnd::UpstreamEnd)]
    );
    assert_eq!(viewer.next().await, None);
}

#[tokio::test]
async fn a_full_feed_is_not_ended() {
    let feed = Feed::new(RelayLimits {
        viewers_per_feed: 1,
        ..limits()
    });
    let caps = caps(2);
    let first = feed.subscribe(&caps).expect("a viewer fits");

    // The per-feed cap refuses the second viewer, but that is fullness, not an end: the
    // probe must not let a caller evict a live feed.
    assert!(feed.subscribe(&caps).is_none());
    assert!(!feed.is_ended());
    assert_eq!(feed.viewers(), 1);
    assert_eq!(caps.used(), 1, "a refusal acquires no slot");

    drop(first);
    assert_eq!(feed.viewers(), 0);
    assert_eq!(caps.used(), 0);
    let _second = feed.subscribe(&caps).expect("the released slot fits again");
    assert!(!feed.is_ended(), "dropping a viewer does not end the feed");
}

#[tokio::test]
async fn the_last_viewer_leaving_is_not_yet_an_end() {
    let feed = Feed::new(limits());
    let caps = caps(16);
    let viewer = feed.subscribe(&caps).expect("a viewer fits");

    drop(viewer);
    assert_eq!(feed.viewers(), 0);
    // Nobody is watching, but `fanout` has not ended the feed yet: an empty feed is not a
    // terminal one.
    assert!(!feed.is_ended());

    feed.end(StreamEnd::ClientGone);
    assert!(feed.is_ended());
}

#[tokio::test]
async fn an_upstream_failure_ends_the_feed() {
    let feed = Feed::new(limits());
    let caps = caps(16);
    let mut viewer = feed.subscribe(&caps).expect("a viewer fits");

    let mut source = ScriptedSource::fails();
    assert_eq!(fanout(&feed, &mut source).await, StreamEnd::UpstreamError);
    assert!(feed.is_ended());
    assert!(feed.subscribe(&caps).is_none());
    assert_eq!(
        drain(&mut viewer).await,
        vec![FeedEvent::End(StreamEnd::UpstreamError)]
    );
    assert!(
        feed.is_ended(),
        "the terminal state outlives the viewer's drain"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_ended_probe_is_monotonic_under_a_concurrent_end() {
    let feed = Feed::new(limits());
    let stop = Arc::new(AtomicBool::new(false));

    let readers: Vec<_> = (0..8)
        .map(|_| {
            let feed = Arc::clone(&feed);
            let stop = Arc::clone(&stop);
            tokio::spawn(async move {
                let mut saw_true = false;
                while !stop.load(Ordering::SeqCst) {
                    if feed.is_ended() {
                        saw_true = true;
                    } else if saw_true {
                        // The probe went back to false: `end` is not monotonic.
                        return false;
                    }
                    tokio::task::yield_now().await;
                }
                // The writer ended the feed before setting `stop`, and the mutex orders
                // the two, so the final read must see the terminal state.
                feed.is_ended()
            })
        })
        .collect();

    // Let the readers start before the state flips, so some are inside the loop when it
    // does.
    tokio::task::yield_now().await;
    feed.end(StreamEnd::UpstreamEnd);
    assert!(feed.is_ended());
    stop.store(true, Ordering::SeqCst);

    for reader in readers {
        assert!(
            reader.await.unwrap(),
            "is_ended must only ever go false -> true"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_subscribers_after_end_all_get_none() {
    let feed = Feed::new(limits());
    let caps = caps(16);
    drop(feed.subscribe(&caps).expect("a viewer fits before the end"));
    feed.end(StreamEnd::ClientGone);
    assert!(feed.is_ended());
    assert_eq!(caps.used(), 0);

    let subscribers: Vec<_> = (0..16)
        .map(|_| {
            let feed = Arc::clone(&feed);
            let caps = Arc::clone(&caps);
            tokio::spawn(async move { feed.subscribe(&caps).is_none() })
        })
        .collect();
    for subscriber in subscribers {
        assert!(
            subscriber.await.unwrap(),
            "a terminal feed refuses every subscriber"
        );
    }
    assert!(feed.is_ended());
    assert_eq!(caps.used(), 0, "refusals acquire no viewer slot");
}

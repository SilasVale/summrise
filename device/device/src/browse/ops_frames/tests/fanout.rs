//! The publisher, target switches and the parked pump.

use super::*;

#[test]
fn publisher_emits_the_v1_contract_and_suppresses_duplicate_cast_frames() {
    let mut publisher = FramePublisher::new(7);
    let first = DeviceFrame {
        data: "QUJD".to_owned(),
        w: 390,
        h: 844,
        at_ms: 1_700_000_000_123,
    };
    let message = publisher.push(&first).expect("a new frame is published");
    assert_eq!(message["frame"]["frame_id"], "dev:7:0");
    assert_eq!(message["frame"]["seq"], 0);
    assert_eq!(message["frame"]["gen"], 7);
    assert_eq!(message["frame"]["ts"], first.at_ms);
    assert_eq!(message["frame"]["w"], 390);
    assert_eq!(message["frame"]["h"], 844);
    assert_eq!(message["frame"]["codec"], "jpeg");
    assert_eq!(message["frame"]["bytes"], 4);
    assert_eq!(message["frame"]["data"], "QUJD");
    assert_eq!(message["transport"], "ws-jpeg");
    assert_eq!(message["label"], "live · WS JPEG");
    assert!(message.get("gap").is_none());

    // The cast reader hands back its newest frame; an unchanged frame is not a new fps sample.
    assert_eq!(publisher.push(&first), None);
    let second = DeviceFrame {
        at_ms: first.at_ms + 40,
        ..first.clone()
    };
    let next = publisher
        .push(&second)
        .expect("a changed frame is published");
    assert_eq!(next["frame"]["seq"], 1);
    assert_eq!(next["frame"]["frame_id"], "dev:7:1");
}

#[test]
fn switching_target_resets_seq_and_generation() {
    let mut publisher = FramePublisher::new(1);
    let frame = DeviceFrame {
        data: "AAAA".to_owned(),
        w: 1280,
        h: 800,
        at_ms: 1_700_000_000_000,
    };
    assert!(publisher.push(&frame).is_some());
    publisher.switch_target(2);
    let next = publisher
        .push(&frame)
        .expect("the new target publishes again");
    assert_eq!(next["frame"]["gen"], 2);
    assert_eq!(next["frame"]["seq"], 0);
    assert_eq!(next["frame"]["frame_id"], "dev:2:0");
}

/// Test mechanism: a paused Tokio clock plus an injected source that counts every cast and
/// yields once, so a hot loop would yield to the test instead of hanging it. With no virtual
/// time advanced the pump must make exactly ONE cast and then park in `sleep`; advancing one
/// virtual second must produce ~50 casts (20 ms cadence), not thousands. The viewer receives
/// one frame because identical cached casts are deduplicated, not re-sent.
#[tokio::test(start_paused = true)]
async fn cast_cache_pump_parks_instead_of_spinning() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    let frame = DeviceFrame {
        data: "QUJD".to_owned(),
        w: 390,
        h: 844,
        at_ms: 1_700_000_000_000,
    };
    let (mut pump, mut arrivals) =
        FrameArrivals::with_poll(4, Duration::from_millis(CAST_CACHE_POLL_MS));
    let casts = Arc::new(AtomicUsize::new(0));
    let counter = casts.clone();
    let sample = frame.clone();
    let producer = tokio::spawn(async move {
        pump.run(|| {
            let counter = counter.clone();
            let sample = sample.clone();
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                // Let the test observe a spinning producer; the pump itself still parks.
                tokio::task::yield_now().await;
                Ok::<_, ()>(sample)
            }
        })
        .await;
    });

    // Give the producer its first turn; virtual time has not moved, so it must be asleep.
    tokio::task::yield_now().await;
    tokio::task::yield_now().await;
    assert_eq!(
        casts.load(Ordering::SeqCst),
        1,
        "a ready cast cache must not be polled again before the park expires"
    );
    assert_eq!(
        arrivals.recv().await,
        Some(FrameArrival::Frame(frame.clone())),
        "one new frame is delivered"
    );

    let before = casts.load(Ordering::SeqCst);
    for _ in 0..50 {
        tokio::time::advance(Duration::from_millis(CAST_CACHE_POLL_MS)).await;
        tokio::task::yield_now().await;
    }
    let after = casts.load(Ordering::SeqCst) - before;
    assert!(
        (1..=50).contains(&after),
        "50 parked 20 ms windows must cost at most 50 casts, not a hot loop: {after}"
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(1), arrivals.recv())
            .await
            .is_err(),
        "identical cached frames must not be re-sent"
    );
    producer.abort();
}

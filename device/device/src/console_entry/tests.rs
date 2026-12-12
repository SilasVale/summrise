//! The entry door's tests: the shared cap, correlated replies, streams and their uplink writers.

use super::link::*;
use super::stream::*;
use super::*;
use crate::console::Outbound;
use crate::entry::upstream::UpstreamError;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use summrise_protocol::{EntryCall, EntryReply};

/// The in-flight cap is atomic: registration checks the bound and inserts in one lock, so
/// a concurrent burst admits at most MAX_IN_FLIGHT waiters however threads interleave.
#[test]
fn the_in_flight_cap_holds_under_concurrent_registration() {
    let (outbound, _dropped) = tokio::sync::mpsc::channel(1);
    let link = EntryLink::new(outbound);
    let admitted = Arc::new(AtomicUsize::new(0));
    std::thread::scope(|scope| {
        for index in 0..(MAX_IN_FLIGHT * 4) as u64 {
            let link = link.clone();
            let admitted = Arc::clone(&admitted);
            scope.spawn(move || {
                let (sender, _answer) = tokio::sync::oneshot::channel();
                if link.try_insert(
                    index + 1,
                    summrise_protocol::ENTRY_OP_EXCHANGE.to_owned(),
                    sender,
                ) {
                    admitted.fetch_add(1, Ordering::SeqCst);
                }
            });
        }
    });
    assert_eq!(
        admitted.load(Ordering::SeqCst),
        MAX_IN_FLIGHT,
        "concurrent registration must admit exactly the cap, never more"
    );
    assert_eq!(
        link.pending.lock().expect("the entry tables").pending.len(),
        MAX_IN_FLIGHT
    );
}

/// One exchange round trip over an in-memory console socket: the frame the entry wrote, the
/// correlated reply, and the refusals the channel itself enforces.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn an_auth_exchange_round_trips_over_the_device_channel() {
    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    let _process_link = process_link();
    install(EntryLink::new(outbound));

    let call = EntryCall::new(
        summrise_protocol::ENTRY_OP_EXCHANGE,
        json!({ "holder": "ab".repeat(32), "credential": { "token": "cd".repeat(32) } }),
    );
    let asking = tokio::spawn(async move { entry_call(call).await });

    // The frame on the wire is the console's request shape, with the entry envelope on it.
    let Outbound::Answer(frame) = written.recv().await.expect("a frame") else {
        panic!("the entry writes a text frame");
    };
    assert_eq!(frame["entry"]["op"], "auth.exchange");
    assert_eq!(frame["entry"]["v"], 1);
    let id = frame["id"].as_u64().expect("a correlation id");

    // An answer for another id reaches nobody; the one for this id does.
    assert!(deliver_reply(
        &json!({ "id": id + 1, "entry_reply": EntryReply::ok(json!({"assertion": "wrong"})) })
            .to_string()
    ));
    assert!(deliver_reply(
        &json!({ "id": id, "entry_reply": EntryReply::ok(json!({"assertion": "right"})) })
            .to_string()
    ));
    let reply = asking.await.expect("the task joins").expect("an answer");
    assert_eq!(reply.body["assertion"], "right");

    // The 64KiB cap is now per-op: it still refuses a bootstrap (`auth.refresh`) reply whole,
    // never handed to the caller.
    let asking = tokio::spawn(async move {
        entry_call(EntryCall::new(
            summrise_protocol::ENTRY_OP_REFRESH,
            json!({}),
        ))
        .await
    });
    let Outbound::Answer(frame) = written.recv().await.expect("a frame") else {
        panic!("the entry writes a text frame");
    };
    let id = frame["id"].as_u64().expect("a correlation id");
    let huge = "a".repeat(summrise_protocol::MAX_ENTRY_BODY_BYTES + 1);
    assert!(deliver_reply(
        &json!({ "id": id, "entry_reply": EntryReply::ok(json!({ "x": huge })) }).to_string()
    ));
    let reply = asking
        .await
        .expect("the task joins")
        .expect("a correlated answer");
    assert!(!reply.ok);
    assert_eq!(reply.body["error"], "malformed");

    // The other per-op arm (B2): an `http.request` reply over 64KiB but under the 8MiB http
    // reply cap is delivered whole - the bootstrap cap must not refuse it.
    let asking = tokio::spawn(async move {
        entry_call(EntryCall::new(
            summrise_protocol::ENTRY_OP_HTTP_REQUEST,
            json!({}),
        ))
        .await
    });
    let Outbound::Answer(frame) = written.recv().await.expect("a frame") else {
        panic!("the entry writes a text frame");
    };
    let id = frame["id"].as_u64().expect("a correlation id");
    let large = "a".repeat(128 * 1024);
    assert!(deliver_reply(
        &json!({ "id": id, "entry_reply": EntryReply::ok(json!({ "x": large })) }).to_string()
    ));
    let reply = asking
        .await
        .expect("the task joins")
        .expect("a correlated answer");
    assert!(
        reply.ok,
        "an http reply over 64KiB is under its own 8MiB cap"
    );
    assert_eq!(
        reply.body["x"].as_str().expect("the carried text").len(),
        128 * 1024
    );

    // And an http reply over the 8MiB cap is refused whole, by its own op's cap.
    let asking = tokio::spawn(async move {
        entry_call(EntryCall::new(
            summrise_protocol::ENTRY_OP_HTTP_REQUEST,
            json!({}),
        ))
        .await
    });
    let Outbound::Answer(frame) = written.recv().await.expect("a frame") else {
        panic!("the entry writes a text frame");
    };
    let id = frame["id"].as_u64().expect("a correlation id");
    let huge = "a".repeat(summrise_protocol::MAX_ENTRY_HTTP_REPLY_BYTES + 1);
    assert!(deliver_reply(
        &json!({ "id": id, "entry_reply": EntryReply::ok(json!({ "x": huge })) }).to_string()
    ));
    let reply = asking
        .await
        .expect("the task joins")
        .expect("a correlated answer");
    assert!(!reply.ok);
    assert_eq!(reply.body["error"], "malformed");
}

// ---- N3: the link stream registry (C3-6) ----

use crate::entry::stream::{
    fanout, upstream_cursor, Feed, FeedEvent, RelayLimits, StreamEnd, StreamSource, Viewer,
    ViewerCaps,
};
use crate::entry::upstream::ConsoleStreamSource;
use base64::Engine as _;
use std::time::Duration;
use summrise_protocol::{
    EntryCallError, EntryStreamFrame, EntryStreamUp, StreamKind, ENTRY_CALL_VERSION,
    ENTRY_OP_STREAM_REQUEST, MAX_ENTRY_STREAM_CHUNK_BYTES, MAX_ENTRY_STREAM_UP_BYTES,
};

/// One valid `stream.request` body: the N1 closed shape with the route this stream targets.
fn stream_body(route: &str) -> serde_json::Value {
    json!({
        "schema": "entry.request.v1",
        "method": "GET",
        "route": route,
        "path": "/events",
        "query": null,
        "headers": {},
        "body_b64": null,
        "assertion": "a".repeat(32),
        "entry_device": "0".repeat(64),
        "request_id": "1".repeat(32),
    })
}

fn chunk(seq: u64, bytes: &[u8]) -> EntryStreamFrame {
    EntryStreamFrame {
        v: ENTRY_CALL_VERSION,
        kind: StreamKind::Chunk,
        seq,
        body_b64: Some(crate::mcp::BASE64.encode(bytes)),
        code: None,
    }
}

fn end(seq: u64) -> EntryStreamFrame {
    EntryStreamFrame {
        v: ENTRY_CALL_VERSION,
        kind: StreamKind::End,
        seq,
        body_b64: None,
        code: None,
    }
}

fn wire(id: u64, frame: &EntryStreamFrame) -> serde_json::Value {
    json!({ "id": id, "entry_stream": serde_json::to_value(frame).expect("a frame value") })
}

fn stream_count(link: &EntryLink) -> usize {
    link.pending.lock().expect("the entry tables").streams.len()
}

/// The process link is one global cell; tests that install it hold this lock so they never
/// race each other's link.
static PROCESS_LINK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn process_link() -> std::sync::MutexGuard<'static, ()> {
    PROCESS_LINK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn relay_limits() -> RelayLimits {
    RelayLimits {
        max_frame: 1024,
        feed_budget: 4096,
        viewer_slots: 64,
        viewers_per_feed: 8,
        idle: Duration::from_secs(60),
    }
}

async fn open_stream_body(
    link: &EntryLink,
    written: &mut tokio::sync::mpsc::Receiver<Outbound>,
    body: serde_json::Value,
) -> (serde_json::Value, ConsoleStreamSource) {
    let source = stream_open_over(Some(link), EntryCall::new(ENTRY_OP_STREAM_REQUEST, body))
        .await
        .expect("a stream opens");
    let Outbound::Answer(frame) = written.recv().await.expect("a frame") else {
        panic!("the entry writes a text frame");
    };
    (frame, source)
}

async fn open_stream(
    link: &EntryLink,
    written: &mut tokio::sync::mpsc::Receiver<Outbound>,
    route: &str,
) -> (serde_json::Value, ConsoleStreamSource) {
    open_stream_body(link, written, stream_body(route)).await
}

async fn drain_viewer(viewer: &mut Viewer) -> Vec<FeedEvent> {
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

/// R1: no link is unavailable; a live link writes the N1 stream call and registers the id.
#[tokio::test]
async fn a_stream_open_without_a_link_is_unavailable() {
    let call = EntryCall::new(ENTRY_OP_STREAM_REQUEST, stream_body("cdp-1"));
    assert_eq!(
        stream_open_over(None, call).await.err(),
        Some(UpstreamError::Unavailable)
    );
}

/// N3-3: the production `stream_open` itself is the seam N5 calls: without a process link it
/// is unavailable, and with one it writes the call, registers the id and keeps the route.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn the_production_stream_open_uses_the_process_link() {
    let _process_link = process_link();
    *cell() = None;
    let call = EntryCall::new(ENTRY_OP_STREAM_REQUEST, stream_body("cdp-1"));
    assert_eq!(
        stream_open(call).await.err(),
        Some(UpstreamError::Unavailable)
    );

    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    let link = EntryLink::new(outbound);
    install(link.clone());
    let source = stream_open(EntryCall::new(
        ENTRY_OP_STREAM_REQUEST,
        stream_body("cdp-1"),
    ))
    .await
    .expect("a stream opens");
    let Outbound::Answer(frame) = written.recv().await.expect("a frame") else {
        panic!("the entry writes a text frame");
    };
    assert_eq!(frame["entry"]["op"], ENTRY_OP_STREAM_REQUEST);
    let id = frame["id"].as_u64().expect("an id");
    assert_eq!(stream_count(&link), 1);
    assert_eq!(source.route(), "cdp-1", "the source keeps the call's route");
    assert!(route_stream(Some(&link), &wire(id, &chunk(0, b"hi"))));
}

/// R1: the frame on the wire is the N1 stream call, and its id is registered for delivery.
#[tokio::test]
async fn a_stream_open_writes_the_frame_and_registers_the_id() {
    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    let link = EntryLink::new(outbound);
    let (frame, mut source) = open_stream(&link, &mut written, "cdp-1").await;
    assert_eq!(frame["entry"]["op"], ENTRY_OP_STREAM_REQUEST);
    assert_eq!(frame["entry"]["v"], 1);
    assert_eq!(frame["entry"]["body"], stream_body("cdp-1"));
    let id = frame["id"].as_u64().expect("an id");
    assert_eq!(stream_count(&link), 1);
    assert!(route_stream(Some(&link), &wire(id, &chunk(0, b"hi"))));
    assert_eq!(
        source.next_chunk().await,
        Some(Ok(Arc::from(b"hi".as_slice())))
    );
}

/// N3-1: `stream_forget` is the free cleanup entry N5/N8 can call - it resolves the process
/// link and deregisters the id.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn the_free_stream_forget_deregisters_the_open_id() {
    let _process_link = process_link();
    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    let link = EntryLink::new(outbound);
    install(link.clone());
    let source = stream_open(EntryCall::new(
        ENTRY_OP_STREAM_REQUEST,
        stream_body("cdp-1"),
    ))
    .await
    .expect("a stream opens");
    let Outbound::Answer(frame) = written.recv().await.expect("a frame") else {
        panic!("the entry writes a text frame");
    };
    let id = frame["id"].as_u64().expect("an id");
    assert_eq!(stream_count(&link), 1);
    stream_forget(id);
    assert_eq!(stream_count(&link), 0, "the free function deregisters");
    drop(source);
    assert_eq!(stream_count(&link), 0);
}

/// R1: a failed write deregisters the id - no half-open stream is left behind.
#[tokio::test]
async fn a_failed_stream_write_leaves_no_registration() {
    let (outbound, written) = tokio::sync::mpsc::channel(1);
    drop(written);
    let link = EntryLink::new(outbound);
    let call = EntryCall::new(ENTRY_OP_STREAM_REQUEST, stream_body("cdp-1"));
    assert_eq!(
        link.open_stream(call).await.err(),
        Some(UpstreamError::Unavailable)
    );
    assert_eq!(stream_count(&link), 0);
}

/// R3: the terminal frame deregisters the id and the feed ends exactly once.
#[tokio::test]
async fn a_terminal_frame_ends_the_feed_exactly_once() {
    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    let link = EntryLink::new(outbound);
    let (frame, mut source) = open_stream(&link, &mut written, "cdp-1").await;
    let id = frame["id"].as_u64().expect("an id");
    let feed = Feed::new(relay_limits());
    let caps = Arc::new(ViewerCaps::new(16));
    let mut viewer = feed.subscribe(&caps).expect("a viewer fits");
    assert!(route_stream(Some(&link), &wire(id, &chunk(0, b"one"))));
    assert!(route_stream(Some(&link), &wire(id, &end(1))));
    assert_eq!(fanout(&feed, &mut source).await, StreamEnd::UpstreamEnd);
    assert_eq!(
        viewer.next().await,
        Some(FeedEvent::Chunk(Arc::from(b"one".as_slice())))
    );
    assert_eq!(
        viewer.next().await,
        Some(FeedEvent::End(StreamEnd::UpstreamEnd))
    );
    assert_eq!(viewer.next().await, None);
    assert_eq!(stream_count(&link), 0, "the terminal frame deregisters");
    // A repeated terminal and a late chunk for the same id now reach nobody.
    assert!(route_stream(Some(&link), &wire(id, &end(2))));
    assert!(route_stream(Some(&link), &wire(id, &chunk(2, b"late"))));
    assert_eq!(stream_count(&link), 0);
    // `Feed::end` is the second line: ending again adds no second terminal event.
    feed.end(StreamEnd::Idle);
    assert_eq!(viewer.next().await, None);
    assert!(
        feed.subscribe(&caps).is_none(),
        "an ended feed takes no viewer"
    );
}

/// R4: an unknown id is dropped whole - consumed, creating and delivering nothing.
#[tokio::test]
async fn a_frame_for_no_registered_stream_is_dropped() {
    let (outbound, _written) = tokio::sync::mpsc::channel(8);
    let link = EntryLink::new(outbound);
    assert!(route_stream(Some(&link), &wire(99, &chunk(0, b"x"))));
    assert!(route_stream(Some(&link), &wire(99, &end(1))));
    assert_eq!(stream_count(&link), 0, "an unknown id creates nothing");
    // With no link at all the member is still consumed, never served as another kind.
    assert!(route_stream(None, &wire(99, &chunk(0, b"x"))));
}

/// R5: a silent stream ends by idle, and dropping the source leaves no registry row.
#[tokio::test]
async fn a_silent_stream_times_out_and_the_source_drop_leaves_no_row() {
    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    let link = EntryLink::new(outbound);
    let (frame, mut source) = open_stream(&link, &mut written, "cdp-1").await;
    let id = frame["id"].as_u64().expect("an id");
    let feed = Feed::new(RelayLimits {
        idle: Duration::from_millis(50),
        ..relay_limits()
    });
    let caps = Arc::new(ViewerCaps::new(16));
    let mut viewer = feed.subscribe(&caps).expect("a viewer fits");
    assert_eq!(fanout(&feed, &mut source).await, StreamEnd::Idle);
    assert_eq!(viewer.next().await, Some(FeedEvent::End(StreamEnd::Idle)));
    assert_eq!(
        stream_count(&link),
        1,
        "the relay timing out does not deregister by itself"
    );
    assert!(
        link.pending
            .lock()
            .expect("the entry tables")
            .streams
            .contains_key(&id),
        "the idle stream is still registered under its id"
    );
    drop(source);
    assert_eq!(
        stream_count(&link),
        0,
        "dropping the source deregisters its id"
    );
}

/// R6a: one cap over both tables, judged under the one lock, in both directions.
#[tokio::test]
async fn the_one_cap_counts_calls_and_streams_together() {
    let (outbound, _written) = tokio::sync::mpsc::channel(64);
    let link = EntryLink::new(outbound);
    for index in 0..MAX_IN_FLIGHT as u64 {
        let (sender, _answer) = tokio::sync::oneshot::channel();
        assert!(link.try_insert(
            index + 1,
            summrise_protocol::ENTRY_OP_EXCHANGE.to_owned(),
            sender
        ));
    }
    let (tx, _rx) = tokio::sync::mpsc::channel(STREAM_CHANNEL_SLOTS);
    assert!(
        !link.try_insert_stream(100, tx),
        "a stream cannot exceed the shared cap"
    );
    let call = EntryCall::new(ENTRY_OP_STREAM_REQUEST, stream_body("cdp-1"));
    assert_eq!(
        link.open_stream(call).await.err(),
        Some(UpstreamError::Unavailable)
    );

    // The other direction: a full stream table refuses a call.
    let (outbound, _written) = tokio::sync::mpsc::channel(64);
    let link = EntryLink::new(outbound);
    for index in 0..MAX_IN_FLIGHT as u64 {
        let (tx, _rx) = tokio::sync::mpsc::channel(STREAM_CHANNEL_SLOTS);
        assert!(link.try_insert_stream(index + 1, tx));
    }
    let (sender, _answer) = tokio::sync::oneshot::channel();
    assert!(!link.try_insert(100, summrise_protocol::ENTRY_OP_EXCHANGE.to_owned(), sender));
}

/// R6a: a concurrent burst of both kinds admits exactly the shared cap, never more.
#[test]
fn a_mixed_burst_admits_exactly_the_shared_cap() {
    let (outbound, _written) = tokio::sync::mpsc::channel(64);
    let link = EntryLink::new(outbound);
    let admitted = Arc::new(AtomicUsize::new(0));
    std::thread::scope(|scope| {
        for index in 0..(MAX_IN_FLIGHT * 4) as u64 {
            let link = link.clone();
            let admitted = Arc::clone(&admitted);
            scope.spawn(move || {
                let took = if index % 2 == 0 {
                    let (sender, _answer) = tokio::sync::oneshot::channel();
                    link.try_insert(
                        index + 1,
                        summrise_protocol::ENTRY_OP_EXCHANGE.to_owned(),
                        sender,
                    )
                } else {
                    let (tx, _rx) = tokio::sync::mpsc::channel(STREAM_CHANNEL_SLOTS);
                    link.try_insert_stream(index + 1, tx)
                };
                if took {
                    admitted.fetch_add(1, Ordering::SeqCst);
                }
            });
        }
    });
    assert_eq!(admitted.load(Ordering::SeqCst), MAX_IN_FLIGHT);
    let tables = link.pending.lock().expect("the entry tables");
    assert_eq!(tables.pending.len() + tables.streams.len(), MAX_IN_FLIGHT);
}

/// R7: ids only increase, and a deregistered id is never revived by a late frame.
#[tokio::test]
async fn stream_ids_only_increase_and_a_dead_id_never_revives() {
    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    let link = EntryLink::new(outbound);
    let (first_frame, mut first_source) = open_stream(&link, &mut written, "cdp-1").await;
    let (second_frame, _second_source) = open_stream(&link, &mut written, "cdp-2").await;
    let first = first_frame["id"].as_u64().expect("an id");
    let second = second_frame["id"].as_u64().expect("an id");
    assert!(first < second, "ids are allocated monotonically");
    assert!(route_stream(Some(&link), &wire(first, &end(0))));
    assert_eq!(first_source.next_chunk().await, None);
    assert!(route_stream(Some(&link), &wire(first, &chunk(1, b"late"))));
    assert_eq!(
        first_source.next_chunk().await,
        Some(Err(())),
        "a late chunk for a dead id is never delivered"
    );
    assert_eq!(stream_count(&link), 1, "the other stream is untouched");
}

/// R8: a skipped, duplicate or backward `seq` is refused at the registry: error terminal,
/// deregistration, and the refused chunk is never delivered.
#[tokio::test]
async fn an_out_of_order_or_duplicate_sequence_ends_the_stream() {
    let cases = [
        (1usize, chunk(2, b"skip")),
        (1, chunk(0, b"duplicate")),
        (2, chunk(0, b"backward")),
    ];
    for (good, bad) in cases {
        let (outbound, mut written) = tokio::sync::mpsc::channel(8);
        let link = EntryLink::new(outbound);
        let (frame, mut source) = open_stream(&link, &mut written, "cdp-1").await;
        let id = frame["id"].as_u64().expect("an id");
        for seq in 0..good as u64 {
            assert!(route_stream(Some(&link), &wire(id, &chunk(seq, b"ok"))));
            assert_eq!(
                source.next_chunk().await,
                Some(Ok(Arc::from(b"ok".as_slice())))
            );
        }
        assert!(route_stream(Some(&link), &wire(id, &bad)));
        assert_eq!(
            source.next_chunk().await,
            Some(Err(())),
            "the refused chunk is not delivered (case {good}/{bad:?})"
        );
        assert_eq!(stream_count(&link), 0, "the registry deregisters the id");
    }
}

/// R8: the sequence is judged before a terminal is delivered - a bad `seq` on `end` is
/// refused the same way, never handed on as a clean end.
#[tokio::test]
async fn a_terminal_frame_with_a_bad_sequence_is_refused_too() {
    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    let link = EntryLink::new(outbound);
    let (frame, mut source) = open_stream(&link, &mut written, "cdp-1").await;
    let id = frame["id"].as_u64().expect("an id");
    assert!(route_stream(Some(&link), &wire(id, &chunk(0, b"one"))));
    assert_eq!(
        source.next_chunk().await,
        Some(Ok(Arc::from(b"one".as_slice())))
    );
    assert!(route_stream(Some(&link), &wire(id, &end(5))));
    assert_eq!(source.next_chunk().await, Some(Err(())));
    assert_eq!(stream_count(&link), 0);
}

/// R9: the N1 `cursor` is forwarded verbatim, and a first connect invents none.
#[tokio::test]
async fn the_cursor_is_forwarded_verbatim_and_never_invented() {
    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    let link = EntryLink::new(outbound);
    let mut body = stream_body("cdp-1");
    let cursor = upstream_cursor(Some("4096")).expect("a Last-Event-ID");
    body["cursor"] = json!(cursor
        .parse::<u64>()
        .expect("the N1 cursor is a u64 offset"));
    let (frame, _source) = open_stream_body(&link, &mut written, body.clone()).await;
    assert_eq!(frame["entry"]["body"], body);
    assert_eq!(frame["entry"]["body"]["cursor"], 4096);

    // A first connect carries no Last-Event-ID: the member stays absent, not null.
    let body = stream_body("cdp-1");
    let (frame, _source) = open_stream_body(&link, &mut written, body.clone()).await;
    assert!(frame["entry"]["body"].get("cursor").is_none());
    assert_eq!(upstream_cursor(None), None);
}

/// R10: two viewers of one production source see the same complete sequence.
#[tokio::test]
async fn two_viewers_of_one_source_see_the_same_chunks() {
    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    let link = EntryLink::new(outbound);
    let (frame, mut source) = open_stream(&link, &mut written, "cdp-1").await;
    let id = frame["id"].as_u64().expect("an id");
    for (seq, bytes) in [(0u64, b"one".as_slice()), (1, b"two"), (2, b"three")] {
        assert!(route_stream(Some(&link), &wire(id, &chunk(seq, bytes))));
    }
    assert!(route_stream(Some(&link), &wire(id, &end(3))));
    let feed = Feed::new(relay_limits());
    let caps = Arc::new(ViewerCaps::new(16));
    let mut fast = feed.subscribe(&caps).expect("a viewer fits");
    let mut slow = feed.subscribe(&caps).expect("a viewer fits");
    let relay = tokio::spawn(async move { fanout(&feed, &mut source).await });
    let fast_events = drain_viewer(&mut fast).await;
    let slow_events = drain_viewer(&mut slow).await;
    assert_eq!(relay.await.expect("the task joins"), StreamEnd::UpstreamEnd);
    assert_eq!(fast_events, slow_events);
    assert_eq!(
        fast_events,
        vec![
            FeedEvent::Chunk(Arc::from(b"one".as_slice())),
            FeedEvent::Chunk(Arc::from(b"two".as_slice())),
            FeedEvent::Chunk(Arc::from(b"three".as_slice())),
            FeedEvent::End(StreamEnd::UpstreamEnd),
        ]
    );
}

/// R10: a slow viewer pays alone - it lags while the fast one keeps up and the feed lives.
#[tokio::test]
async fn a_slow_viewer_lags_alone_while_the_feed_survives() {
    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    let link = EntryLink::new(outbound);
    let (frame, mut source) = open_stream(&link, &mut written, "cdp-1").await;
    let id = frame["id"].as_u64().expect("an id");
    let feed = Feed::new(RelayLimits {
        viewer_slots: 2,
        ..relay_limits()
    });
    let caps = Arc::new(ViewerCaps::new(16));
    let mut fast = feed.subscribe(&caps).expect("a viewer fits");
    let mut slow = feed.subscribe(&caps).expect("a viewer fits");
    let relay = tokio::spawn(async move { fanout(&feed, &mut source).await });
    for (seq, bytes) in [(0u64, b"one".as_slice()), (1, b"two"), (2, b"three")] {
        assert!(route_stream(Some(&link), &wire(id, &chunk(seq, bytes))));
        assert_eq!(
            fast.next().await,
            Some(FeedEvent::Chunk(Arc::from(bytes))),
            "the fast viewer keeps up"
        );
    }
    assert!(route_stream(Some(&link), &wire(id, &end(3))));
    assert_eq!(
        fast.next().await,
        Some(FeedEvent::End(StreamEnd::UpstreamEnd))
    );
    assert_eq!(relay.await.expect("the task joins"), StreamEnd::UpstreamEnd);
    let events = drain_viewer(&mut slow).await;
    assert!(
        events
            .iter()
            .any(|event| matches!(event, FeedEvent::Lagged(_))),
        "the slow viewer lagged alone: {events:?}"
    );
    assert_eq!(events.last(), Some(&FeedEvent::End(StreamEnd::UpstreamEnd)));
    let chunks: Vec<&Arc<[u8]>> = events
        .iter()
        .filter_map(|event| match event {
            FeedEvent::Chunk(chunk) => Some(chunk),
            _ => None,
        })
        .collect();
    assert_eq!(
        chunks.last().map(|chunk| chunk.as_ref()),
        Some(b"three".as_slice())
    );
    assert_eq!(stream_count(&link), 0);
}

/// R11: the per-chunk bound belongs to the N1 shape - this slice never mints a second gate.
#[test]
fn an_oversized_stream_frame_is_refused_at_the_protocol_layer() {
    let frame = EntryStreamFrame {
        v: ENTRY_CALL_VERSION,
        kind: StreamKind::Chunk,
        seq: 0,
        body_b64: Some(crate::mcp::BASE64.encode(vec![0u8; MAX_ENTRY_STREAM_CHUNK_BYTES])),
        code: None,
    };
    assert_eq!(frame.validate(), Err(EntryCallError::Malformed));
}

/// R11: a decoded chunk over the relay's frame ceiling ends the feed with `Budget` exactly
/// once - the relay's own bound, not a second copy of the protocol's.
#[tokio::test]
async fn an_over_cap_chunk_ends_the_feed_with_budget_not_a_second_gate() {
    let feed = Feed::new(RelayLimits {
        max_frame: 8,
        ..relay_limits()
    });
    let caps = Arc::new(ViewerCaps::new(16));
    let mut viewer = feed.subscribe(&caps).expect("a viewer fits");
    let (tx, rx) = tokio::sync::mpsc::channel(4);
    tx.send(Ok(chunk(0, &[7u8; 9])))
        .await
        .expect("the frame queues");
    tx.send(Ok(end(1))).await.expect("the frame queues");
    let mut source = ConsoleStreamSource::new("cdp-1".to_owned(), rx);
    assert_eq!(fanout(&feed, &mut source).await, StreamEnd::Budget);
    assert_eq!(viewer.next().await, Some(FeedEvent::End(StreamEnd::Budget)));
}

/// R11/D3b: the N2 frame shape the console actually sends, taken through `route_stream` into
/// the source. It passes the protocol's `validate()` and decodes to its payload, and under a
/// relay `max_frame` below its length it ends the feed with the relay's own `Budget` - exactly
/// once at the return and once at the viewer - not a second copy of the protocol gate.
#[tokio::test]
async fn an_n2_chunk_routed_to_the_source_ends_the_feed_with_budget_once() {
    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    let link = EntryLink::new(outbound);

    // The N2 frame: a chunk carrying its payload as base64, inside the protocol's bound.
    let frame = EntryStreamFrame {
        v: ENTRY_CALL_VERSION,
        kind: StreamKind::Chunk,
        seq: 0,
        body_b64: Some(crate::mcp::BASE64.encode(vec![7u8; 9])),
        code: None,
    };
    assert!(
        frame.validate().is_ok(),
        "the N2 frame is within the protocol bound"
    );

    // Through the route: the frame reaches the source and decodes to its 9-byte payload.
    let (opened, mut decoded) = open_stream(&link, &mut written, "cdp-1").await;
    let id = opened["id"].as_u64().expect("an id");
    assert!(route_stream(Some(&link), &wire(id, &frame)));
    let Some(Ok(bytes)) = decoded.next_chunk().await else {
        panic!("the routed N2 frame decodes");
    };
    assert_eq!(bytes.len(), 9, "the N2 payload, not its base64 text");

    // Through the relay: the same validated frame shape again, now under a `max_frame`
    // below its length, so only the relay's ceiling can end it.
    let (opened, mut source) = open_stream(&link, &mut written, "cdp-1").await;
    let id = opened["id"].as_u64().expect("an id");
    assert!(route_stream(Some(&link), &wire(id, &frame)));
    let feed = Feed::new(RelayLimits {
        max_frame: 8,
        ..relay_limits()
    });
    let caps = Arc::new(ViewerCaps::new(16));
    let mut viewer = feed.subscribe(&caps).expect("a viewer fits");
    assert_eq!(fanout(&feed, &mut source).await, StreamEnd::Budget);
    assert_eq!(viewer.next().await, Some(FeedEvent::End(StreamEnd::Budget)));
    assert_eq!(viewer.next().await, None, "the end event is delivered once");

    drop(decoded);
    drop(source);
    assert_eq!(stream_count(&link), 0, "both opened streams deregister");
}

/// R12: the serve route takes a stream frame once; a malformed frame carrying both members
/// is never delivered twice, and a pure reply frame is declined with no side effect.
#[tokio::test]
async fn the_serve_route_takes_a_stream_frame_once_and_never_double_delivers() {
    let (outbound, _written) = tokio::sync::mpsc::channel(8);
    let link = EntryLink::new(outbound);
    let (tx, mut rx) = tokio::sync::mpsc::channel(STREAM_CHANNEL_SLOTS);
    assert!(link.try_insert_stream(7, tx));
    let (reply_tx, mut reply_rx) = tokio::sync::oneshot::channel();
    assert!(link.try_insert(7, summrise_protocol::ENTRY_OP_EXCHANGE.to_owned(), reply_tx));

    // A pure reply frame is not a stream frame: no member, no side effect.
    let reply_only = json!({ "id": 7, "entry_reply": EntryReply::ok(json!({})) }).to_string();
    assert!(!deliver_stream(&reply_only));
    assert_eq!(stream_count(&link), 1);
    assert_eq!(
        link.pending.lock().expect("the entry tables").pending.len(),
        1
    );

    // The stream route runs first: a frame with both members is taken exactly once.
    let both = json!({
        "id": 7,
        "entry_stream": serde_json::to_value(chunk(0, b"one")).expect("a frame value"),
        "entry_reply": EntryReply::ok(json!({ "assertion": "never" })),
    });
    assert!(route_stream(Some(&link), &both));
    let delivered = rx.recv().await.expect("the stream frame");
    assert_eq!(delivered.expect("an ok frame").kind, StreamKind::Chunk);
    assert!(rx.try_recv().is_err(), "exactly one delivery");
    assert!(reply_rx.try_recv().is_err(), "the reply waiter was not fed");
    assert_eq!(
        link.pending.lock().expect("the entry tables").pending.len(),
        1,
        "the reply registration is untouched"
    );

    // With no link the member is still consumed, never served as another kind.
    let text = json!({
        "id": u64::MAX,
        "entry_stream": serde_json::to_value(chunk(0, b"x")).expect("a frame value"),
    })
    .to_string();
    assert!(deliver_stream(&text));
}

/// GU-N3-3: the delivery channel is bounded - exactly its capacity fits, and one more
/// deregisters the id and closes the sender; the receiver drains then sees the close.
#[tokio::test]
async fn the_stream_channel_is_bounded_and_a_full_one_deregisters_the_id() {
    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    let link = EntryLink::new(outbound);
    let (frame, mut source) = open_stream(&link, &mut written, "cdp-1").await;
    let id = frame["id"].as_u64().expect("an id");
    for seq in 0..STREAM_CHANNEL_SLOTS as u64 {
        assert!(
            route_stream(Some(&link), &wire(id, &chunk(seq, b"x"))),
            "frame {seq} fits"
        );
    }
    assert_eq!(stream_count(&link), 1, "a full channel is still registered");
    assert!(route_stream(
        Some(&link),
        &wire(id, &chunk(STREAM_CHANNEL_SLOTS as u64, b"x"))
    ));
    assert_eq!(stream_count(&link), 0);
    for _ in 0..STREAM_CHANNEL_SLOTS {
        assert!(matches!(source.next_chunk().await, Some(Ok(_))));
    }
    assert_eq!(source.next_chunk().await, Some(Err(())));
}

// ---- N7-S1: the uplink write half ----

/// One written frame, as the serve loop would receive it.
async fn written_frame(written: &mut tokio::sync::mpsc::Receiver<Outbound>) -> serde_json::Value {
    match written.recv().await.expect("a written frame") {
        Outbound::Answer(value) => value,
        Outbound::Push { .. } => panic!("the entry writes a text frame"),
    }
}

/// Open one stream and keep the id the wire frame allocated.
async fn open_stream_with_up(
    link: &EntryLink,
    written: &mut tokio::sync::mpsc::Receiver<Outbound>,
    route: &str,
) -> (u64, ConsoleStreamSource) {
    let (frame, source) = open_stream(link, written, route).await;
    let id = frame["id"].as_u64().expect("an id");
    (id, source)
}

/// The write half rides the same id the downstream source reads, and only one id exists.
#[tokio::test]
async fn an_opened_stream_carries_the_uplink_writer_on_its_own_id() {
    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    let link = EntryLink::new(outbound);
    let (id, source) = open_stream_with_up(&link, &mut written, "ops.frames").await;
    let up = source
        .up()
        .expect("the link's seam attaches the write half");
    assert_eq!(up.id(), id);
    assert_eq!(stream_count(&link), 1);
}

/// R6 shape at the seam: every browser body is forwarded verbatim as `EntryStreamUp`, on the
/// open id, through the same writer the open frame used.
#[tokio::test]
async fn the_uplink_writer_forwards_each_body_verbatim_on_the_same_id() {
    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    let link = EntryLink::new(outbound);
    let (id, source) = open_stream_with_up(&link, &mut written, "ops.frames").await;
    let up = source.up().expect("a write half");
    for body in [
        json!({ "target": "dev1" }),
        json!({ "keyframe": true }),
        json!({ "pause": true }),
        json!({ "list_targets": true }),
    ] {
        let frame = EntryStreamUp {
            v: ENTRY_CALL_VERSION,
            body: body.clone(),
        };
        up.write(frame.clone()).await.expect("the up frame writes");
        let value = written_frame(&mut written).await;
        let read: summrise_protocol::Frame =
            serde_json::from_value(value.clone()).expect("the N1 frame reads");
        assert_eq!(read.id, id);
        assert_eq!(read.entry_stream_up, Some(frame));
        assert!(read.entry.is_none(), "no call member rides the up frame");
        assert_eq!(
            value["entry_stream_up"]["body"], body,
            "the body is verbatim"
        );
    }
}

/// Two streams have two ids, and a clone of one writer keeps writing only its own id.
#[tokio::test]
async fn a_cloned_uplink_writer_keeps_the_one_id_and_streams_do_not_share_it() {
    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    let link = EntryLink::new(outbound);
    let (first_id, first) = open_stream_with_up(&link, &mut written, "ops.frames").await;
    let (second_id, second) = open_stream_with_up(&link, &mut written, "ops.frames").await;
    assert_ne!(first_id, second_id);
    let first_up = first.up().expect("a write half");
    let clone = first_up.clone();
    for up in [first_up, clone] {
        up.write(EntryStreamUp {
            v: ENTRY_CALL_VERSION,
            body: json!({ "target": "dev1" }),
        })
        .await
        .expect("the up frame writes");
        let value = written_frame(&mut written).await;
        assert_eq!(value["id"].as_u64(), Some(first_id));
    }
    assert_eq!(second.up().expect("a write half").id(), second_id);
}

/// A forgotten stream is closed: the write is refused and nothing reaches the socket.
#[tokio::test]
async fn the_uplink_writer_is_refused_after_the_stream_is_forgotten() {
    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    let link = EntryLink::new(outbound);
    let (id, source) = open_stream_with_up(&link, &mut written, "ops.frames").await;
    let up = source.up().expect("a write half");
    link.forget_stream(id);
    assert_eq!(
        up.write(EntryStreamUp {
            v: ENTRY_CALL_VERSION,
            body: json!({}),
        })
        .await,
        Err(UpstreamError::Unavailable)
    );
    assert!(written.try_recv().is_err(), "nothing is written");
}

/// Dropping the source runs its deregistration, so a surviving writer clone is refused too.
#[tokio::test]
async fn the_uplink_writer_is_refused_after_the_source_drops() {
    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    let link = EntryLink::new(outbound);
    let (_, source) = open_stream_with_up(&link, &mut written, "ops.frames").await;
    let up = source.up().expect("a write half");
    drop(source);
    assert_eq!(stream_count(&link), 0);
    assert_eq!(
        up.write(EntryStreamUp {
            v: ENTRY_CALL_VERSION,
            body: json!({}),
        })
        .await,
        Err(UpstreamError::Unavailable)
    );
}

/// The downstream terminal frame deregisters the stream: the up half closes with it.
#[tokio::test]
async fn the_uplink_writer_is_refused_after_a_downstream_terminal() {
    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    let link = EntryLink::new(outbound);
    let (id, source) = open_stream_with_up(&link, &mut written, "ops.frames").await;
    let up = source.up().expect("a write half");
    assert!(route_stream(Some(&link), &wire(id, &end(0))));
    assert_eq!(
        up.write(EntryStreamUp {
            v: ENTRY_CALL_VERSION,
            body: json!({}),
        })
        .await,
        Err(UpstreamError::Unavailable)
    );
}

/// The socket closing is an error, never a silent success.
#[tokio::test]
async fn the_uplink_writer_is_refused_when_the_socket_closes() {
    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    let link = EntryLink::new(outbound);
    let (_, source) = open_stream_with_up(&link, &mut written, "ops.frames").await;
    let up = source.up().expect("a write half");
    drop(written);
    assert_eq!(
        up.write(EntryStreamUp {
            v: ENTRY_CALL_VERSION,
            body: json!({}),
        })
        .await,
        Err(UpstreamError::Unavailable)
    );
}

/// The N1 shape's own gates run before a write: a wrong version or an over-cap body is
/// refused with nothing written.
#[tokio::test]
async fn the_uplink_writer_refuses_a_malformed_or_over_cap_frame() {
    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    let link = EntryLink::new(outbound);
    let (_, source) = open_stream_with_up(&link, &mut written, "ops.frames").await;
    let up = source.up().expect("a write half");
    assert_eq!(
        up.write(EntryStreamUp {
            v: ENTRY_CALL_VERSION + 1,
            body: json!({}),
        })
        .await,
        Err(UpstreamError::Malformed)
    );
    assert!(written.try_recv().is_err(), "nothing is written");
    assert_eq!(
        up.write(EntryStreamUp {
            v: ENTRY_CALL_VERSION,
            body: json!({ "x": "a".repeat(MAX_ENTRY_STREAM_UP_BYTES) }),
        })
        .await,
        Err(UpstreamError::Malformed)
    );
    assert!(written.try_recv().is_err(), "nothing is written");
}

/// A source built without the link has no write half: the seam belongs to the link.
#[tokio::test]
async fn a_source_built_without_the_link_has_no_uplink_writer() {
    let (_tx, rx) = tokio::sync::mpsc::channel(STREAM_CHANNEL_SLOTS);
    let source = ConsoleStreamSource::new("cdp-1".to_owned(), rx);
    assert!(source.up().is_none());
}

/// The production `stream_open` attaches the write half too, on the id it wrote.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn the_production_stream_open_attaches_the_uplink_writer() {
    let _process_link = process_link();
    *cell() = None;
    let (outbound, mut written) = tokio::sync::mpsc::channel(8);
    install(EntryLink::new(outbound));
    let source = stream_open(EntryCall::new(
        ENTRY_OP_STREAM_REQUEST,
        stream_body("ops.frames"),
    ))
    .await
    .expect("a stream opens");
    let frame = written_frame(&mut written).await;
    let id = frame["id"].as_u64().expect("an id");
    let up = source.up().expect("the write half");
    assert_eq!(up.id(), id);
    up.write(EntryStreamUp {
        v: ENTRY_CALL_VERSION,
        body: json!({ "target": "dev1" }),
    })
    .await
    .expect("the up frame writes");
    assert_eq!(written_frame(&mut written).await["id"].as_u64(), Some(id));
}

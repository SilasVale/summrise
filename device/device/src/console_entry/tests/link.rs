//! Entry door tests: the link tables and the one shared cap.

use super::*;
use crate::entry::upstream::UpstreamError;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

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

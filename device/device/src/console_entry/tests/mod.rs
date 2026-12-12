//! The entry door's tests: the shared cap, correlated replies, streams and their uplink writers.

mod link;
mod reply;
mod stream;

// The submodules read these through `use super::*`; the globs live here once so each
// submodule needs one line of its own.
#[allow(unused_imports)]
use super::link::*;
#[allow(unused_imports)]
use super::stream::*;
#[allow(unused_imports)]
use super::*;

use crate::console::Outbound;
use crate::entry::stream::{FeedEvent, RelayLimits, Viewer};
use crate::entry::upstream::ConsoleStreamSource;
use base64::Engine as _;
use serde_json::json;
use std::time::Duration;
use summrise_protocol::EntryCall;
use summrise_protocol::{
    EntryStreamFrame, StreamKind, ENTRY_CALL_VERSION, ENTRY_OP_STREAM_REQUEST,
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

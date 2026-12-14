//! The entry door's tests: the shared cap, correlated replies, streams and their uplink writers.

mod link;
mod reply;
mod stream;

// The submodules read these through `use super::*`; the globs live here once so each
// submodule needs one line of its own.
#[allow(unused_imports)]
use super::link::*;
#[allow(unused_imports)]
use super::reply::*;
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

fn wire(id: u64, frame: &EntryStreamFrame) -> serde_json::Value {
    json!({ "id": id, "entry_stream": serde_json::to_value(frame).expect("a frame value") })
}

/// The process link is one global cell; tests that install it hold this lock so they never
/// race each other's link.
static PROCESS_LINK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn process_link() -> std::sync::MutexGuard<'static, ()> {
    PROCESS_LINK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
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

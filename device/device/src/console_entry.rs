//! The entry's request half of the device console channel.
//!
//! The console link ([`crate::console`]) is one WebSocket the device opened: the console sends
//! frames and the device answers them. The entry door needs the opposite direction for its two
//! bootstrap calls, so this module keeps a small in-flight map on the same socket: a request is
//! assigned an id, written as an [`EntryCall`] frame, and its answer is delivered back to the
//! waiting caller by [`deliver_reply`].
//!
//! **Bounded, correlated, and never trusted by position.** At most [`MAX_IN_FLIGHT`] calls wait at
//! once, every waiter is keyed by the id it wrote, an answer for an id nobody waits for is dropped,
//! and a call that waits longer than [`REPLY_TIMEOUT`] gives up and forgets its id - so a late
//! answer cannot reach a later request.
//!
//! The link is installed by the serve loop that owns the socket, per process (one device has one
//! console link); with no link installed, an entry call is simply unavailable.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use summrise_protocol::{
    EntryCall, EntryReply, EntryStreamFrame, EntryStreamUp, StreamKind, ENTRY_OP_HTTP_REQUEST,
    MAX_ENTRY_BODY_BYTES, MAX_ENTRY_HTTP_REPLY_BYTES,
};

use crate::console::Outbound;
use crate::entry::upstream::{ConsoleStreamSource, ControlPlane, UpstreamError, UpstreamFuture};

/// The most entry calls in flight at once.
pub(crate) const MAX_IN_FLIGHT: usize = 16;

/// How long one entry call waits for the console's answer.
pub(crate) const REPLY_TIMEOUT: Duration = Duration::from_secs(30);

/// How many frames one stream's delivery channel holds before the stream is deregistered.
///
/// The channel is bounded and delivery is a `try_send`: a full one deregisters the stream and
/// closes its sender, so the serve loop never waits on a slow consumer (GU-N3-3).
pub(crate) const STREAM_CHANNEL_SLOTS: usize = 64;

/// One registered waiter, with the operation it asked for.
///
/// The operation travels with the registration so [`deliver_reply`] can apply the reply cap that
/// belongs to the call the correlation id names (per-op gate: bootstrap 64KiB, http reply 8MiB) -
/// the cap is decided from the registered op, never guessed from a reply length.
struct PendingWaiter {
    op: String,
    sender: tokio::sync::oneshot::Sender<EntryReply>,
}

/// Why a stream's delivery channel closed with no terminal frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StreamFail {
    /// The registry deregistered the stream or the link went away: no terminal frame follows.
    Closed,
}

/// One open stream's delivery half: the sender its source reads, and the last accepted `seq`.
struct StreamEntry {
    tx: tokio::sync::mpsc::Sender<Result<EntryStreamFrame, StreamFail>>,
    last_seq: Option<u64>,
}

/// The entry's correlated tables.
///
/// One lock over both is the shared-cap ruling (④): a call and a stream are judged against
/// [`MAX_IN_FLIGHT`] together, so neither kind can slip past the cap while the other counts.
struct LinkTables {
    pending: HashMap<u64, PendingWaiter>,
    streams: HashMap<u64, StreamEntry>,
}

type Tables = Arc<Mutex<LinkTables>>;

/// The write half and the in-flight map of one live console socket.
#[derive(Clone)]
pub(crate) struct EntryLink {
    /// The socket's one writer: the serve loop drains this channel onto the wire.
    outbound: tokio::sync::mpsc::Sender<Outbound>,
    /// Both correlated tables (one-shot waiters and open streams) under their shared cap.
    pending: Tables,
    next_id: Arc<AtomicU64>,
}

/// The process's current link, replaced whenever a socket opens.
static LINK: OnceLock<Mutex<Option<EntryLink>>> = OnceLock::new();

fn cell() -> MutexGuard<'static, Option<EntryLink>> {
    LINK.get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl EntryLink {
    /// A link over one socket's writer.
    pub(crate) fn new(outbound: tokio::sync::mpsc::Sender<Outbound>) -> Self {
        Self {
            outbound,
            pending: Arc::new(Mutex::new(LinkTables {
                pending: HashMap::new(),
                streams: HashMap::new(),
            })),
            next_id: Arc::new(AtomicU64::new(1)),
        }
    }

    /// Register one waiter if the in-flight cap still has room, checking the bound and
    /// inserting under the same lock so a concurrent burst can never admit more than
    /// [`MAX_IN_FLIGHT`] waiters however threads interleave.
    fn try_insert(
        &self,
        id: u64,
        op: String,
        sender: tokio::sync::oneshot::Sender<EntryReply>,
    ) -> bool {
        let mut tables = self.pending.lock().expect("the entry tables");
        if tables.pending.len() + tables.streams.len() >= MAX_IN_FLIGHT {
            return false;
        }
        tables.pending.insert(id, PendingWaiter { op, sender });
        true
    }

    /// Register one open stream under the same shared cap and the same lock as [`Self::try_insert`].
    fn try_insert_stream(
        &self,
        id: u64,
        tx: tokio::sync::mpsc::Sender<Result<EntryStreamFrame, StreamFail>>,
    ) -> bool {
        let mut tables = self.pending.lock().expect("the entry tables");
        if tables.pending.len() + tables.streams.len() >= MAX_IN_FLIGHT {
            return false;
        }
        tables
            .streams
            .insert(id, StreamEntry { tx, last_seq: None });
        true
    }

    /// Forget one stream: drop its sender, so its source drains what is queued and then fails.
    ///
    /// The registry itself deregisters inline under its lock; the handler's cleanup entry is the
    /// free [`stream_forget`] (N5), which resolves the process link for it.
    fn forget_stream(&self, id: u64) {
        self.pending
            .lock()
            .expect("the entry tables")
            .streams
            .remove(&id);
    }

    /// Open one stream over this link: allocate its id, register it, and write the N1 call.
    ///
    /// No acknowledgement is awaited (GU-N3-1): the write is the open, and a first-frame timeout
    /// is the relay's idle bound, never [`REPLY_TIMEOUT`].
    // The id-less form is the N3 contract's (`l433` §1.2.3) and the tests' entry; the production
    // seam uses [`Self::open_stream_registered`] so the source can deregister on drop.
    #[allow(dead_code)]
    async fn open_stream(
        &self,
        call: EntryCall,
    ) -> Result<tokio::sync::mpsc::Receiver<Result<EntryStreamFrame, StreamFail>>, UpstreamError>
    {
        self.open_stream_registered(call).await.map(|(_, rx)| rx)
    }

    /// [`Self::open_stream`] keeping the allocated id, so the production source can deregister
    /// itself when it is dropped.
    async fn open_stream_registered(
        &self,
        call: EntryCall,
    ) -> Result<
        (
            u64,
            tokio::sync::mpsc::Receiver<Result<EntryStreamFrame, StreamFail>>,
        ),
        UpstreamError,
    > {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = tokio::sync::mpsc::channel(STREAM_CHANNEL_SLOTS);
        if !self.try_insert_stream(id, tx) {
            return Err(UpstreamError::Unavailable);
        }
        let frame = summrise_protocol::Frame::entry(id, call);
        let value = match serde_json::to_value(frame) {
            Ok(value) => value,
            Err(_) => {
                self.forget_stream(id);
                return Err(UpstreamError::Malformed);
            }
        };
        if self.outbound.send(Outbound::Answer(value)).await.is_err() {
            self.forget_stream(id);
            return Err(UpstreamError::Unavailable);
        }
        Ok((id, rx))
    }

    /// Ask the control plane one question and wait for its correlated answer.
    async fn call(&self, call: EntryCall) -> Result<EntryReply, UpstreamError> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (sender, answer) = tokio::sync::oneshot::channel();
        if !self.try_insert(id, call.op.clone(), sender) {
            return Err(UpstreamError::Unavailable);
        }
        let frame = summrise_protocol::Frame::entry(id, call);
        let value = serde_json::to_value(frame).map_err(|_| UpstreamError::Malformed)?;
        if self.outbound.send(Outbound::Answer(value)).await.is_err() {
            self.pending
                .lock()
                .expect("the entry tables")
                .pending
                .remove(&id);
            return Err(UpstreamError::Unavailable);
        }
        match tokio::time::timeout(REPLY_TIMEOUT, answer).await {
            Ok(Ok(reply)) => Ok(reply),
            Ok(Err(_)) => Err(UpstreamError::Unavailable),
            Err(_) => {
                self.pending
                    .lock()
                    .expect("the entry tables")
                    .pending
                    .remove(&id);
                Err(UpstreamError::Timeout)
            }
        }
    }
}

/// Make `link` the process's current console link (the serve loop calls this as its socket opens).
pub(crate) fn install(link: EntryLink) {
    *cell() = Some(link);
}

/// One entry call over the current link, or [`UpstreamError::Unavailable`] without one.
pub(crate) async fn entry_call(call: EntryCall) -> Result<EntryReply, UpstreamError> {
    let link = cell().clone().ok_or(UpstreamError::Unavailable)?;
    link.call(call).await
}

/// Open one stream over the current link, or [`UpstreamError::Unavailable`] without one.
///
/// The [`EntryCall`] is assembled by the caller (N5/N6/N8), which fills the N1 `cursor` member
/// from [`crate::entry::stream::upstream_cursor`]; this seam forwards the body verbatim and
/// invents no cursor.
#[allow(dead_code)]
pub(crate) async fn stream_open(call: EntryCall) -> Result<ConsoleStreamSource, UpstreamError> {
    let link = cell().clone();
    stream_open_over(link.as_ref(), call).await
}

/// The body of [`stream_open`] over a named link (or none), shared with its tests so neither
/// keeps a second copy of the route extraction or the deregistration wiring.
async fn stream_open_over(
    link: Option<&EntryLink>,
    call: EntryCall,
) -> Result<ConsoleStreamSource, UpstreamError> {
    let Some(link) = link else {
        return Err(UpstreamError::Unavailable);
    };
    let route = call
        .body
        .get("route")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let (id, rx) = link.open_stream_registered(call).await?;
    let up = StreamUp {
        id,
        outbound: link.outbound.clone(),
        tables: Arc::clone(&link.pending),
    };
    let tables = Arc::clone(&link.pending);
    Ok(ConsoleStreamSource::with_cleanup(route, rx, move || {
        tables
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .streams
            .remove(&id);
    })
    .with_up(up))
}

/// Forget one open stream by id over the process's current link; with no link there is nothing
/// to forget.
#[allow(dead_code)]
pub(crate) fn stream_forget(id: u64) {
    if let Some(link) = cell().clone() {
        link.forget_stream(id);
    }
}

/// The uplink write half of one open stream: the same frame id the downstream source reads, and
/// the link's one writer.
///
/// It is [`Clone`] and carries no id the caller can choose: every frame it writes names the id the
/// open allocated, so one stream can never write into another's id space and there is no second
/// id space to keep in step. A write is refused once the stream is deregistered (a terminal
/// downstream frame, [`stream_forget`], or the source's drop) or the console socket closes - never
/// a silent success into a dead stream.
#[derive(Clone)]
// The N7 frames handler is the production caller; this lane only tests the seam.
#[allow(dead_code)]
pub(crate) struct StreamUp {
    /// The id the open allocated, shared with the downstream source.
    id: u64,
    /// The link's one writer; the serve loop drains it onto the socket.
    outbound: tokio::sync::mpsc::Sender<Outbound>,
    /// The registry this stream lives in, so a write can tell a closed stream from a live one.
    tables: Tables,
}

impl StreamUp {
    /// The frame id shared with the downstream source.
    // The N7 frames handler reads it for its records; this lane only tests it.
    #[allow(dead_code)]
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    /// Write one upstream frame over the link's writer.
    ///
    /// The N1 shape judges itself (version and serialized cap) before anything is written; a
    /// stream no longer registered, or a socket that closed, is [`UpstreamError::Unavailable`].
    // The N7 frames handler is the production caller; this lane only tests the seam.
    #[allow(dead_code)]
    pub(crate) async fn write(&self, up: EntryStreamUp) -> Result<(), UpstreamError> {
        up.validate().map_err(|_| UpstreamError::Malformed)?;
        let live = self
            .tables
            .lock()
            .expect("the entry tables")
            .streams
            .contains_key(&self.id);
        if !live {
            return Err(UpstreamError::Unavailable);
        }
        let value = up_frame_value(self.id, up).ok_or(UpstreamError::Malformed)?;
        self.outbound
            .send(Outbound::Answer(value))
            .await
            .map_err(|_| UpstreamError::Unavailable)
    }
}

/// The wire value of one upstream frame: `{"id": N, "entry_stream_up": {...}}`.
///
/// Built through the N1 [`summrise_protocol::Frame`] shape - never by hand - so the member names
/// and their omission stay the protocol's, not this seam's.
#[allow(dead_code)]
fn up_frame_value(id: u64, up: EntryStreamUp) -> Option<serde_json::Value> {
    let frame = summrise_protocol::Frame {
        id,
        mcp: None,
        subscribe: None,
        events: None,
        unsubscribe: None,
        grant: None,
        token: None,
        principal: None,
        trace: None,
        control: None,
        entry: None,
        revocations: None,
        entry_stream: None,
        entry_stream_up: Some(up),
    };
    serde_json::to_value(frame).ok()
}

/// Route one inbound text as an entry reply; `true` when it was one.
///
/// An answer for an id nobody waits for is dropped: a stale or hostile frame must never reach a
/// different request.
pub(crate) fn deliver_reply(text: &str) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return false;
    };
    let Some(reply) = value.get("entry_reply") else {
        return false;
    };
    let Some(id) = value.get("id").and_then(serde_json::Value::as_u64) else {
        return true;
    };
    // The waiter this id names carries its operation (registered in `call` under the same id),
    // so the reply cap below is chosen by that op. An id nobody waits for is dropped whole: with
    // no waiter there is no op to identify and nobody to deliver to.
    let waiter = cell().as_ref().and_then(|link| {
        link.pending
            .lock()
            .expect("the entry tables")
            .pending
            .remove(&id)
    });
    let Some(waiter) = waiter else {
        return true;
    };
    let mut reply = serde_json::from_value::<EntryReply>(reply.clone())
        .unwrap_or_else(|_| EntryReply::refused("malformed"));
    // Per-op reply bound (Lead R2 / B2): bootstrap replies keep the 64KiB wire cap, an
    // `http.request` reply may carry up to the 8MiB http reply cap. A body over its op's cap is
    // refused whole rather than buffered into the entry's small state. The op is the registered
    // one above - never inferred from the reply length.
    let cap = if waiter.op == ENTRY_OP_HTTP_REQUEST {
        MAX_ENTRY_HTTP_REPLY_BYTES
    } else {
        MAX_ENTRY_BODY_BYTES
    };
    if serde_json::to_vec(&reply.body).map_or(true, |body| body.len() > cap) {
        reply = EntryReply::refused("malformed");
    }
    let _ = waiter.sender.send(reply);
    true
}

/// Route one inbound text as an entry stream frame; `true` when it carried the stream member.
///
/// Like [`deliver_reply`], a frame for an id nobody registered is consumed and dropped: a stale
/// or hostile frame must never open a stream or reach another one.
pub(crate) fn deliver_stream(text: &str) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return false;
    };
    let link = cell().clone();
    route_stream(link.as_ref(), &value)
}

/// The routing body of [`deliver_stream`], with the link named so a test needs no process link.
///
/// The decision is made and applied under the table lock: a terminal frame is delivered and its
/// id deregistered in one step, so a late frame for the same id can never find it again. `seq` is
/// enforced here (the registry layer): the first frame is 0 and each next is exactly one more;
/// a skipped, repeated or backward sequence is refused as an error terminal, never delivered.
fn route_stream(link: Option<&EntryLink>, value: &serde_json::Value) -> bool {
    let Some(frame_value) = value.get("entry_stream") else {
        return false;
    };
    let Some(id) = value.get("id").and_then(serde_json::Value::as_u64) else {
        return true;
    };
    let Some(link) = link else {
        return true;
    };
    let mut tables = link.pending.lock().expect("the entry tables");
    let Some(entry) = tables.streams.get_mut(&id) else {
        return true;
    };
    let tx = entry.tx.clone();
    let accepted = match serde_json::from_value::<EntryStreamFrame>(frame_value.clone()) {
        Ok(frame) if frame.validate().is_ok() => {
            if entry.last_seq.map_or(0, |seq| seq + 1) == frame.seq {
                entry.last_seq = Some(frame.seq);
                Some(frame)
            } else {
                None
            }
        }
        _ => None,
    };
    match accepted {
        Some(frame) => {
            let terminal = !matches!(frame.kind, StreamKind::Chunk);
            if tx.try_send(Ok(frame)).is_err() || terminal {
                tables.streams.remove(&id);
            }
        }
        None => {
            let _ = tx.try_send(Err(StreamFail::Closed));
            tables.streams.remove(&id);
        }
    }
    true
}

/// The production control plane: the device's one console link.
pub(crate) struct LinkedControlPlane;

impl ControlPlane for LinkedControlPlane {
    fn call<'a>(
        &'a self,
        call: EntryCall,
    ) -> UpstreamFuture<'a, Result<EntryReply, UpstreamError>> {
        Box::pin(async move { entry_call(call).await })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::AtomicUsize;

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
    async fn written_frame(
        written: &mut tokio::sync::mpsc::Receiver<Outbound>,
    ) -> serde_json::Value {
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
}

//! The device channel: the one WebSocket each device keeps to the console.
//!
//! The device dials out, so the console needs no inbound port on the device. A channel is a JSON
//! envelope exchange: the console sends `{"id","mcp":{...},"grant":{...}}`, and the device answers
//! `{"id","result":{...}}` or `{"id","error":{...}}`. The grant travels with every request so the
//! device can re-verify the operator's authorization offline rather than trusting this frame's word
//! for it. The id correlates the answer with the waiter; an id nobody is waiting for is logged and
//! dropped, because a stale or malicious answer must not reach a different request.
//!
//! The console keeps **at most one live channel per device**. A second channel replaces the first:
//! the old socket receives a Close frame naming the reason, and its unanswered requests fail as
//! disconnected. This is what makes a device reconnect after a network change without a stale
//! channel swallowing its answers.
//!
//! **THE TWO BOUNDARIES ARE AUDIT LINES.** A channel that becomes live appends `device.joined`, and
//! one that genuinely ends appends `device.left` — `kind: "device"`, `caller: "console"`, and the
//! event in `tool`. The pair is what `/fleet` subtracts to say how long a machine was away, and it
//! lives in the audit rather than in this registry so the answer survives a console restart between
//! the close and the reopen. A replacement writes only a join: the device stayed up.
//!
//! **Every queue is bounded.** One frame may wait for one socket, but no more than
//! [`CHANNEL_CAPACITY`] may; a producer that finds the queue full gets [`RequestError::Busy`] instead
//! of adding a request body the device may never read. At most [`MAX_IN_FLIGHT_PER_DEVICE`] requests
//! are in flight for one device, counting the wait for a channel. A socket that has not accepted a
//! frame within [`SEND_TIMEOUT`] is wedged: the request gets [`RequestError::SendTimeout`] and the
//! channel is closed rather than allowed to accumulate.
//!
//! A request that arrives while no channel is live (a device between connections, or one whose
//! channel was just replaced) waits up to [`RECONNECT_WAIT`] for the next channel instead of being
//! refused at once. The proxy turns that timeout into a retryable 503, so an operator's client can
//! retry rather than lose the call.

use std::collections::{HashMap, VecDeque};
#[cfg(test)]
use std::sync::atomic::Ordering;
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::sync::{mpsc, Notify};

use crate::audit::Audit;
use crate::directory::ServiceDirectory;
use crate::grants::GrantEnvelope;
use crate::workspace::WorkspaceId;
#[cfg(test)]
use summrise_protocol::ServiceName;
use summrise_protocol::{EntryStreamUp, PrincipalCredential};

mod control;
mod guards;
mod inbound;
mod lifecycle;
mod reads;
mod registry;
mod request;
mod serve;
mod state;
mod status;
mod subscribe;
mod trace;
mod types;

use control::{ControlDelivery, RevocationDelivery};
use inbound::query_target;
pub use state::RetryNote;
use state::{Announced, ChannelState};
use types::{Answer, OpenChannel, Outbound, Pending};
pub(crate) use types::{Answered, PumpItem, Reply, RequestError};
pub(crate) use types::{
    EntryIngress, StreamDenied, StreamRegistration, CHANNEL_CAPACITY, MAX_IN_FLIGHT_PER_DEVICE,
    RECONNECT_WAIT, REPLY_TIMEOUT, SEND_TIMEOUT,
};

/// What authorizes one request on the wire: the legacy signed grant, the console's permanent token
/// scope, or the C1 portable principal credential. The device accepts all three
/// (`remote::Admitted`); the console sends whichever the caller's credential is, and exactly one.
// The Token arm lands before the /mcp handlers switch to it (both ship together); until then only
// the tests construct it.
pub(crate) enum RequestAuth<'a> {
    Grant(&'a GrantEnvelope),
    Token(&'a TokenScope),
    /// The C1 portable principal credential. It is forwarded whole and never verified here: the
    /// console has no workspace pin, so the device's one `authorize` pass is the only decision.
    Principal(&'a PrincipalCredential),
}

impl RequestAuth<'_> {
    /// The tool patterns this request authorizes, in the order the credential named them.
    pub(crate) fn tools(&self) -> &[String] {
        match self {
            RequestAuth::Grant(grant) => &grant.grant.tools,
            RequestAuth::Token(scope) => &scope.scopes,
            RequestAuth::Principal(_) => principal_tools(),
        }
    }

    /// Put the one authority this request carries on its frame.
    ///
    /// One writer for both frame senders: a new authority member cannot reach one of them and
    /// miss the other.
    fn attach(&self, frame: &mut summrise_protocol::Frame) {
        match self {
            RequestAuth::Grant(grant) => frame.grant = Some((*grant).clone()),
            RequestAuth::Token(scope) => frame.token = Some((*scope).clone()),
            RequestAuth::Principal(credential) => frame.principal = Some((*credential).clone()),
        }
    }
}

/// The tool patterns a principal credential authorizes at this console.
///
/// None of them are known here. The console has no workspace pin, so it cannot verify the
/// assertion; reading its `services` claim as a local allow-list would be a second, weaker
/// authorization in front of the device's one pass. `*` keeps the local pre-check and the
/// `tools/list` filter permissive, and the device narrows.
fn principal_tools() -> &'static [String] {
    static ALL: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| vec!["*".to_owned()])
}

pub(crate) use summrise_protocol::TokenScope;

mod presence;

pub(crate) use presence::{PresenceRow, MAX_PRESENCE_ROWS, PRESENCE_WINDOW};
// Kept at this path for the presence tests and the `presence_view_capped` doc, which are its
// only readers in this module; nothing in the lib build reads it directly.
#[allow(unused_imports)]
pub(crate) use presence::DEVICE_REPORT_INTERVAL;

pub(crate) struct ChannelRegistry {
    next_request: AtomicU64,
    next_generation: AtomicU64,
    /// Requests in flight per device, including the wait for a channel.
    in_flight: Mutex<HashMap<String, usize>>,
    /// The deepest the outbound queues have ever been, for the operator's health route.
    peak_queued: AtomicUsize,
    /// Where a channel's two boundaries are written, when the console gave the registry a sink.
    ///
    /// **THE OUTAGE IS NOT KEPT HERE.** The registry used to hold the pair in a map, so a console
    /// restarted between a close and the reopen forgot the start and the fleet could not say how long
    /// the machine was gone. The two moments are audit lines ([`Audit`]) now, and the registry's only
    /// job is to write them at the moment each happens.
    audit: Option<Audit>,
    /// The console's clock, so a boundary line carries the same time as the audit's other lines.
    now: std::sync::Arc<dyn Fn() -> u64 + Send + Sync>,
    /// What each device has applied and what it is still owed: the epoch delivery ledger.
    ///
    /// One record per device, never a queue of frames: a device is owed the newest epoch, and the
    /// epoch it reports applying is the acknowledgement that clears it.
    control: Mutex<ControlDelivery>,
    revocation: Mutex<RevocationDelivery>,
    /// Wakes a request waiting for a channel to open.
    changed: Notify,
    send_timeout: Duration,
    reply_timeout: Duration,
    /// This process's prefix for the `trace.call` it mints: unique per console, so a trace from a
    /// console that restarted is not mistaken for one of this process's own.
    trace_prefix: String,
    /// How many traces this process has minted; the second half of an id, always increasing.
    next_trace: AtomicU64,
    /// The traces this process minted, newest last, bounded.
    ///
    /// A device relays every journal event it publishes, including the `call.*` pair of a call this
    /// console proxied. That call is already a row from the console's own audit, so relaying the
    /// device's half as well would show one call twice; this set is how the relay tells its own
    /// calls from the panel's, a mesh peer's and a direct loopback client's, which must still reach
    /// the page.
    minted_traces: Mutex<VecDeque<String>>,
    /// The service names each device's live channel registered, bounded by the directory's own
    /// ceilings. A row belongs to one channel: it is cleared when that channel is replaced or
    /// closed, because a name nobody is serving any more must not resolve.
    directory: Mutex<ServiceDirectory>,
    /// This store's pre-Task-8 namespace: an in-memory sentinel, not the persisted
    /// `workspace.json` identity. The legacy wrapper uses it on open and subscribe so its path is
    /// unchanged until Task 8 threads the verified principal through `subscribe_for`.
    local: WorkspaceId,
    /// The entry door's dispatch, installed by the router that serves it. `None` means this
    /// console has no entry: an entry frame is refused like any unknown frame.
    entry: Mutex<Option<crate::entry::EntryHandler>>,
    /// The entry door's stream dispatch: its frames ride the pump channel rather than a unary
    /// reply. Installed with the entry handler; `None` keeps stream calls on the unary arm.
    entry_stream: Mutex<Option<crate::entry::EntryStreamHandler>>,
    /// The entry door's upstream receive arm, installed with the stream dispatch.
    entry_stream_up: Mutex<Option<crate::entry::EntryStreamUpHandler>>,
    /// What each device announced on its channel, grouped by frame section.
    announced: Announced,
    /// The live channels and everything that belongs to one device's socket.
    state: ChannelState,
}

impl ChannelRegistry {
    /// Install the entry dispatch (the router owns it; a later install replaces an earlier one).
    pub(crate) fn set_entry(&self, handler: crate::entry::EntryHandler) {
        *lock(&self.entry) = Some(handler);
    }

    /// Install the stream dispatch and its upstream receive arm (a later install replaces them).
    pub(crate) fn install_entry_stream(
        &self,
        stream: crate::entry::EntryStreamHandler,
        up: crate::entry::EntryStreamUpHandler,
    ) {
        *lock(&self.entry_stream) = Some(stream);
        *lock(&self.entry_stream_up) = Some(up);
    }

    /// Answer one inbound entry call, or `None` when the text is not one.
    ///
    /// The handler is cloned out of the lock before it is awaited: a slow exchange must not hold
    /// the registry's lock, and a later install must still be visible to the next frame.
    /// `device_id` is this channel's authenticated peer: it rides along as the call's caller
    /// candidate, because it is the one caller fact the body itself can never claim.
    async fn entry_answer(&self, device_id: &str, text: &str) -> Option<String> {
        let value: Value = serde_json::from_str(text).ok()?;
        let id = value.get("id").and_then(Value::as_u64)?;
        let call = value.get("entry")?.clone();
        let handler = lock(&self.entry).clone();
        let reply = match (
            handler,
            serde_json::from_value::<summrise_protocol::EntryCall>(call),
        ) {
            (Some(handler), Ok(call)) => handler(device_id.to_owned(), call).await,
            (Some(_), Err(_)) => summrise_protocol::EntryReply::refused("malformed"),
            (None, _) => summrise_protocol::EntryReply::refused("entry_not_enabled"),
        };
        Some(json!({ "id": id, "entry_reply": reply }).to_string())
    }

    /// Route one inbound text frame through the entry door's stream half, if it is one.
    ///
    /// A downstream `stream.request` is spawned, never awaited inline (the serve loop must keep
    /// reading): its `stream_id -> FeedKey`/cursor registration is inserted and its frames go
    /// into the pump. An `entry_stream_up` frame reaches the receive arm once, with the
    /// registered feed key of its id (or none). Anything else is left to [`Self::entry_answer`].
    pub(crate) async fn entry_ingress(
        &self,
        device_id: &str,
        text: &str,
        pump: &mpsc::Sender<(u64, PumpItem)>,
        registrations: &mut HashMap<u64, StreamRegistration>,
        tasks: &mut Vec<tokio::task::JoinHandle<()>>,
    ) -> EntryIngress {
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            return EntryIngress::PassThrough;
        };
        let Some(id) = value.get("id").and_then(Value::as_u64) else {
            return EntryIngress::PassThrough;
        };
        if let Some(up) = value.get("entry_stream_up") {
            // A shape the frozen frame type rejects (version, closed fields, cap) is intercepted
            // with zero forwarding: the receive arm only ever sees a valid frame.
            let handler = lock(&self.entry_stream_up).clone();
            let up = serde_json::from_value::<EntryStreamUp>(up.clone())
                .ok()
                .filter(|up| up.validate().is_ok());
            if let (Some(handler), Some(up)) = (handler, up) {
                let feed = registrations.get(&id).and_then(|row| row.feed_key.clone());
                handler(feed.as_ref(), &up);
            }
            return EntryIngress::Handled;
        }
        let Some(entry) = value.get("entry") else {
            return EntryIngress::PassThrough;
        };
        let Ok(call) = serde_json::from_value::<summrise_protocol::EntryCall>(entry.clone()) else {
            return EntryIngress::PassThrough;
        };
        if call.op != summrise_protocol::ENTRY_OP_STREAM_REQUEST {
            return EntryIngress::PassThrough;
        }
        let Some(handler) = lock(&self.entry_stream).clone() else {
            // No stream dispatch installed: the unary arm answers this op as it always did.
            return EntryIngress::PassThrough;
        };
        registrations.insert(
            id,
            StreamRegistration {
                feed_key: query_target(&call.body)
                    .map(|target| crate::entry::FeedKey::new(&target)),
                cursor: crate::entry::stream_cursor(&call.body),
            },
        );
        let sink: crate::entry::EntryStreamSink = {
            let pump = pump.clone();
            Arc::new(move |frame| {
                let pump = pump.clone();
                Box::pin(async move { pump.send((id, PumpItem::Stream(frame))).await.is_ok() })
            })
        };
        let reply_pump = pump.clone();
        let device_id = device_id.to_owned();
        tasks.push(tokio::spawn(async move {
            if let Some(reply) = handler(device_id, call, sink).await {
                let _ = reply_pump.send((id, PumpItem::Reply(reply))).await;
            }
        }));
        EntryIngress::Handled
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The console's side of a channel with no socket behind it, for tests that drive a real route.
///
/// The frames are what the console actually wrote (after the same serialization the socket gets),
/// and the answer goes into the same pending map the serve loop fills, so a test reads the wire
/// rather than a mock of it.
#[cfg(test)]
pub(crate) struct TestChannel {
    /// The live generation this console side belongs to: a test records frames for it.
    generation: u64,
    commands: mpsc::Receiver<Outbound>,
    pending: Pending,
}

#[cfg(test)]
impl TestChannel {
    /// The next text frame the console wrote, accepted as a live socket would accept it.
    pub(crate) async fn next_frame(&mut self) -> Value {
        loop {
            match self.commands.recv().await.expect("the channel stays open") {
                Outbound::Text {
                    frame, accepted, ..
                } => {
                    let _ = accepted.send(Ok(()));
                    return serde_json::from_str(&frame).expect("the console writes JSON frames");
                }
                Outbound::Control { .. } => continue,
                Outbound::Close(reason) => panic!("the channel closed before a frame: {reason}"),
            }
        }
    }

    /// The next control-only frame the console wrote, skipping call traffic.
    pub(crate) async fn next_control_frame(&mut self) -> Value {
        loop {
            match self.commands.recv().await.expect("the channel stays open") {
                Outbound::Control { frame } => {
                    return serde_json::from_str(&frame).expect("the console writes JSON frames");
                }
                Outbound::Text { accepted, .. } => {
                    let _ = accepted.send(Ok(()));
                }
                Outbound::Close(reason) => {
                    panic!("the channel closed before a control frame: {reason}")
                }
            }
        }
    }

    /// The next control-only frame if one is already queued, without waiting.
    pub(crate) fn try_control_frame(&mut self) -> Option<Value> {
        loop {
            match self.commands.try_recv() {
                Ok(Outbound::Control { frame }) => {
                    return Some(serde_json::from_str(&frame).expect("the console writes JSON"));
                }
                Ok(Outbound::Text { accepted, .. }) => {
                    let _ = accepted.send(Ok(()));
                }
                Ok(Outbound::Close(reason)) => {
                    panic!("the channel closed before a control frame: {reason}")
                }
                Err(_) => return None,
            }
        }
    }

    /// Answer request `id` the way a device would: a result or an error envelope.
    pub(crate) fn answer(&self, id: u64, reply: Result<Value, Value>) {
        let sender = lock(&self.pending)
            .remove(&id)
            .unwrap_or_else(|| panic!("request {id} is waiting"));
        let _ = sender.send(Ok(Answered {
            reply: match reply {
                Ok(value) => Reply::Result(value),
                Err(value) => Reply::Error(value),
            },
            journal_seq: None,
        }));
    }
}

#[cfg(test)]
impl ChannelRegistry {
    /// Open a channel with no socket: the test reads what the console wrote and answers it.
    pub(crate) async fn open_for_test(&self, device_id: &str) -> TestChannel {
        let open = self.open(device_id).await;
        TestChannel {
            generation: open.generation,
            commands: open.commands,
            pending: open.pending,
        }
    }

    /// A registry whose clock a test moves by hand, for tests in sibling modules (the router's).
    pub(crate) fn test_with_clock(start_ms: u64) -> (Self, Arc<AtomicU64>) {
        let clock = Arc::new(AtomicU64::new(start_ms));
        let reader = clock.clone();
        let mut registry = Self::new();
        registry.now = Arc::new(move || reader.load(Ordering::Relaxed));
        (registry, clock)
    }

    /// Bring `device_id` online in `workspace` with `services`, for tests in sibling modules.
    pub(crate) async fn test_bring_online(
        &self,
        workspace: &WorkspaceId,
        device_id: &str,
        services: &[&str],
    ) {
        self.admit_for(device_id, workspace);
        let open = self.open(device_id).await;
        self.record_frame(device_id, open.generation);
        let names: Vec<ServiceName> = services
            .iter()
            .map(|name| ServiceName::parse(name).expect("a test service name"))
            .collect();
        self.register_services(device_id, open.generation, &names);
    }
}

#[cfg(test)]
mod tests;

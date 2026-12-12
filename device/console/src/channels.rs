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
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot, Notify};

use crate::audit::{self, Audit, Caller, DeviceGapClaim};
use crate::directory::ServiceDirectory;
use crate::grants::GrantEnvelope;
use crate::workspace::WorkspaceId;
use summrise_protocol::{EntryStreamFrame, EntryStreamUp, PrincipalCredential, ServiceName};

mod control;
mod inbound;
mod request;
mod serve;
mod status;

use control::{ControlDelivery, RevocationDelivery};
use inbound::query_target;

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

pub(crate) use presence::{MAX_PRESENCE_ROWS, PRESENCE_WINDOW};
// Kept at this path for the presence tests and the `presence_view_capped` doc, which are its
// only readers in this module; nothing in the lib build reads it directly.
#[allow(unused_imports)]
pub(crate) use presence::DEVICE_REPORT_INTERVAL;

/// How long a request waits for a channel to exist before it is refused as retryable.
pub(crate) const RECONNECT_WAIT: Duration = Duration::from_secs(2);

/// How many outbound frames may wait for one device's socket.
pub(crate) const CHANNEL_CAPACITY: usize = 64;

/// One item the stream pump carries from a spawned stream task to the serve loop: a downstream
/// frame under its call's frame id, or the one unary reply an unopened stream answers.
pub(crate) enum PumpItem {
    Stream(EntryStreamFrame),
    Reply(summrise_protocol::EntryReply),
}

/// What one inbound text frame was: intercepted by the entry door, or left to the answer parser.
pub(crate) enum EntryIngress {
    Handled,
    PassThrough,
}

/// One open stream's registration on this channel: the feed its upstream frames ask, and the
/// cursor it opened at.
///
/// This map is the N3 same-shape table's passthrough half (ruling C2): this slice only inserts
/// what the request already validated; the table's implementation and lookups are N3's.
pub(crate) struct StreamRegistration {
    pub(crate) feed_key: Option<crate::entry::FeedKey>,
    /// Read by the N3 registry slice, not here: N2 registers the validated value unchanged.
    #[allow(dead_code)]
    pub(crate) cursor: Option<u64>,
}

/// How many requests may be in flight for one device, counting the wait for a channel.
pub(crate) const MAX_IN_FLIGHT_PER_DEVICE: usize = 32;

/// How long one socket has to accept a frame before the channel is treated as wedged.
pub(crate) const SEND_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a device has to answer a frame the socket accepted.
///
/// The console is the operator's proxy, not the device's execution host: a device busy with a PTY or
/// a slow disk must not hang the operator's request for ever. Thirty seconds is the design's bound on
/// the proxied call; the answer is a 504 that says the device may still be working.
pub(crate) const REPLY_TIMEOUT: Duration = Duration::from_secs(30);

/// What a device can answer a proxied request with.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Reply {
    /// The device's `result` value.
    Result(Value),
    /// The device's `error` value.
    Error(Value),
}

/// Why a follow on a device's channel was refused before it could reach the device.
///
/// `Copy + Eq` so Task 8 can match it in a handler and map only the workspace arm to
/// `WS_STREAM_DENIED`; neither arm ever carries an owner id or a frame body.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum StreamDenied {
    /// The calling workspace does not own the device. The code is the wire code, nothing else.
    WorkspaceDenied(&'static str),
    /// The channel could not serve the follow for an existing transport reason.
    Request(RequestError),
}

/// Why a device exchange ended without an answer.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum RequestError {
    /// No live channel for this device; nothing was written, so a retry is safe.
    Offline,
    /// The channel failed during or after writing the frame, so delivery is uncertain. The device
    /// may have executed the request; a blind retry could execute it twice.
    Disconnected,
    /// The device's outbound queue or in-flight cap is full; nothing was written.
    Busy,
    /// The socket did not accept the frame inside [`SEND_TIMEOUT`]; the channel was closed.
    SendTimeout,
    /// The socket accepted the frame, but the device did not answer inside [`REPLY_TIMEOUT`].
    ///
    /// Without this bound the operator's request waits forever behind a device that took the frame
    /// and stopped working — the canary hit exactly that: an `/mcp` call that never returned while
    /// the device's process was wedged. The device may still be working on it, so a blind retry
    /// could execute the request twice; the answer says so rather than pretending it failed cleanly.
    ReplyTimeout,
}

/// The answer a waiter receives: the device's reply, or the reason it will never arrive.
/// One machine answer, with the position it names for this call's outcome half.
///
/// The device puts the journal `seq` on the frame (never inside the JSON-RPC body, which an MCP
/// client sees). The console's proxied path writes it on its audit line, so a row can be read back
/// from the machine by its own sequence instead of guessed from two clocks.
#[derive(Debug)]
pub(crate) struct Answered {
    pub(crate) reply: Reply,
    /// The machine journal's `seq` for the outcome half, when the device named one.
    pub(crate) journal_seq: Option<u64>,
}

type Answer = Result<Answered, RequestError>;

/// A frame queued for the socket.
enum Outbound {
    Text {
        id: u64,
        frame: String,
        /// Completed once the socket accepts the frame, with the transport error if it does not.
        accepted: oneshot::Sender<Result<(), RequestError>>,
    },
    /// A control-only fact: no correlation id, no pending waiter, no answer expected.
    Control {
        frame: String,
    },
    Close(&'static str),
}

/// One live channel, as the registry sees it.
struct Live {
    generation: u64,
    /// The console clock at the join this socket opened: the return half of a device-reported gap.
    joined_at_ms: u64,
    outbound: mpsc::Sender<Outbound>,
    pending: Pending,
    /// When a frame last arrived on THIS socket, or `None` until one does.
    ///
    /// The clock belongs to the channel, not the device: a replacement starts empty, because the
    /// old socket's last frame is not evidence that the new one is alive.
    last_frame_ms: Option<u64>,
}

/// The requests waiting for an answer, keyed by the envelope id.
type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Answer>>>>;

/// Milliseconds since the Unix epoch, for a registry with no console clock of its own.
fn system_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// This process's prefix for the `trace.call` values it mints: eight random bytes as hex.
///
/// Randomness, not a pid or a clock: a console that restarts must not mint a trace an earlier
/// process already used, or the device journal would show two different calls under one id.
fn mint_trace_prefix() -> String {
    use rand_core::{OsRng, RngCore};

    let mut bytes = [0u8; 8];
    OsRng.fill_bytes(&mut bytes);
    let mut text = String::with_capacity(20);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    format!("console-{text}")
}

/// How the attempt before a device's current one ended, as that device reported it on connecting.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RetryNote {
    /// How many attempts had failed before the one that carried this note.
    pub attempts: u8,
    /// The failure in a sentence, or empty when the device sent none.
    pub reason: String,
}

pub(crate) struct ChannelRegistry {
    next_request: AtomicU64,
    next_generation: AtomicU64,
    live: Mutex<HashMap<String, Live>>,
    /// The moment the console last saw any frame from each device, since it started.
    ///
    /// This outlives a channel: closing the socket must not erase when the device was last heard.
    /// It is a record, not a presence claim — [`online`](Self::online) asks the live channel, so a
    /// reopened channel that has sent nothing still reads offline even while this moment is recent.
    last_frames: Mutex<HashMap<String, u64>>,
    /// Requests in flight per device, including the wait for a channel.
    in_flight: Mutex<HashMap<String, usize>>,
    /// The deepest the outbound queues have ever been, for the operator's health route.
    peak_queued: AtomicUsize,
    /// The version each device announced when it opened its channel, for the operator's device list.
    versions: Mutex<HashMap<String, String>>,
    /// The machine name each device announced, for an operator list that reads like a list of machines.
    names: Mutex<HashMap<String, String>>,
    /// The last host facts each device sent over its channel: the machine, its sessions, and where
    /// the per-user helper landed. Kept after a channel closes, because "last known" is what an
    /// operator needs to read a device that is down.
    hosts: Mutex<HashMap<String, serde_json::Value>>,
    /// The last update story each device sent, as the device wrote it: the version it runs, its last
    /// start's verdict and the updater's last answer. A separate map from `hosts` because it is a
    /// separate section of the frame, and the console carries it through unchanged; a device that
    /// has never sent one has no entry, which is what lets the page draw nothing new for it.
    updates: Mutex<HashMap<String, serde_json::Value>>,
    /// How the attempt before the current channel ended, per device. It arrives ON the next connect:
    /// a device cannot report a failure over the connection that failed, so the story is one attempt
    /// behind, and the label in the page says so.
    retries: Mutex<HashMap<String, RetryNote>>,
    /// Where a channel's two boundaries are written, when the console gave the registry a sink.
    ///
    /// **THE OUTAGE IS NOT KEPT HERE.** The registry used to hold the pair in a map, so a console
    /// restarted between a close and the reopen forgot the start and the fleet could not say how long
    /// the machine was gone. The two moments are audit lines ([`Audit`]) now, and the registry's only
    /// job is to write them at the moment each happens.
    audit: Option<Audit>,
    /// The console's clock, so a boundary line carries the same time as the audit's other lines.
    now: std::sync::Arc<dyn Fn() -> u64 + Send + Sync>,
    /// The capability list each device announced. The console offers a terminal stream only to a
    /// device that names `terminal.stream`; an older build would fail to parse the frame and say
    /// nothing, which is a hung stream rather than a fallback.
    caps: Mutex<HashMap<String, Vec<String>>>,
    /// The control-state version each device advertised in its status frame. A device that never
    /// advertised it gets no control frame: an old build must never see an unknown frame.
    control_features: Mutex<HashMap<String, u32>>,
    /// The revocation version each device advertised; absent is an old device.
    revocation_features: Mutex<HashMap<String, u32>>,
    /// What each device has applied and what it is still owed: the epoch delivery ledger.
    ///
    /// One record per device, never a queue of frames: a device is owed the newest epoch, and the
    /// epoch it reports applying is the acknowledgement that clears it.
    control: Mutex<ControlDelivery>,
    revocation: Mutex<RevocationDelivery>,
    /// The live terminal subscriptions, by the frame id that opened each one. A `term` frame on the
    /// channel is delivered here and never mistaken for an answer.
    streams: Mutex<HashMap<u64, mpsc::Sender<Value>>>,
    /// The last device journal sequence seen per device, so a reconnect asks for the row after it
    /// rather than starting live-only. This outlives a channel: the socket closing is not the
    /// device's journal ending.
    event_seqs: Mutex<HashMap<String, u64>>,
    /// Device-reported gaps claimed on this process's current join generation, per device.
    ///
    /// Process-local and derived at read time: a claim is not an audit row, so a console restart
    /// withholds the duration rather than inventing one from another clock.
    device_gaps: Mutex<HashMap<String, DeviceGapClaim>>,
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
    /// Which workspace owns each device's channel. A follow is served only to that workspace.
    /// Owners are in-process facts, never put on a frame, in an error, or on disk.
    owners: Mutex<HashMap<String, WorkspaceId>>,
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
}

/// How many of this process's traces the relay remembers.
///
/// The window only has to outlive the device's relay of a call's own pair, which happens within the
/// call itself; a thousand is many minutes of the busiest fleet measured, and keeps the set small.
const MINTED_TRACES: usize = 1024;

impl ChannelRegistry {
    pub(crate) fn new() -> Self {
        Self::with_send_timeout(SEND_TIMEOUT)
    }

    /// The registry with an injected send bound, so a test can observe a wedged socket without
    /// waiting five seconds.
    pub(crate) fn with_send_timeout(send_timeout: Duration) -> Self {
        Self::with_timeouts(send_timeout, REPLY_TIMEOUT)
    }

    /// The registry with both bounds injected: the socket's accept and the device's answer.
    pub(crate) fn with_timeouts(send_timeout: Duration, reply_timeout: Duration) -> Self {
        Self {
            next_request: AtomicU64::new(0),
            next_generation: AtomicU64::new(0),
            live: Mutex::new(HashMap::new()),
            last_frames: Mutex::new(HashMap::new()),
            in_flight: Mutex::new(HashMap::new()),
            peak_queued: AtomicUsize::new(0),
            versions: Mutex::new(HashMap::new()),
            names: Mutex::new(HashMap::new()),
            retries: Mutex::new(HashMap::new()),
            hosts: Mutex::new(HashMap::new()),
            updates: Mutex::new(HashMap::new()),
            caps: Mutex::new(HashMap::new()),
            control_features: Mutex::new(HashMap::new()),
            control: Mutex::new(ControlDelivery::default()),
            revocation_features: Mutex::new(HashMap::new()),
            revocation: Mutex::new(RevocationDelivery::default()),
            streams: Mutex::new(HashMap::new()),
            event_seqs: Mutex::new(HashMap::new()),
            device_gaps: Mutex::new(HashMap::new()),
            audit: None,
            now: std::sync::Arc::new(system_now_ms),
            changed: Notify::new(),
            send_timeout,
            reply_timeout,
            trace_prefix: mint_trace_prefix(),
            next_trace: AtomicU64::new(0),
            minted_traces: Mutex::new(VecDeque::new()),
            owners: Mutex::new(HashMap::new()),
            directory: Mutex::new(ServiceDirectory::new()),
            local: WorkspaceId::mint(),
            entry: Mutex::new(None),
            entry_stream: Mutex::new(None),
            entry_stream_up: Mutex::new(None),
        }
    }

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

    /// The `trace.call` for one proxied exchange: this process's prefix, a counter, and nothing that
    /// can repeat after a restart.
    ///
    /// The console mints it, sends it on the frame, and writes it on the audit line; the device puts
    /// it on both halves of its journal pair. That one value is the only join the two records have —
    /// two clocks are not the same fact — and it is also how the relay recognises a call it already
    /// shows (see [`Self::relays_call`]).
    pub(crate) fn mint_trace(&self) -> String {
        let n = self.next_trace.fetch_add(1, Ordering::Relaxed);
        let trace = format!("{}-{n}", self.trace_prefix);
        let mut minted = lock(&self.minted_traces);
        minted.push_back(trace.clone());
        while minted.len() > MINTED_TRACES {
            minted.pop_front();
        }
        trace
    }

    /// Whether `trace.call` on a relayed journal event is one this console minted.
    ///
    /// True means the console's own audit line is already the operator's record of that call, so the
    /// device's half must not be relayed as well. False — including a trace this console did not
    /// mint — means the call came from the panel, a mesh peer or a loopback client, and the relay is
    /// the only way the page ever sees it.
    fn relays_call(&self, event: &Value) -> bool {
        let call = event
            .pointer("/event/trace/call")
            .or_else(|| event.pointer("/trace/call"))
            .and_then(Value::as_str);
        match call {
            Some(call) => !lock(&self.minted_traces).iter().any(|trace| trace == call),
            None => true,
        }
    }

    /// The registry that records each channel's two boundaries in `audit`, on the console's clock.
    ///
    /// Without one (every unit test that only drives requests) a boundary is not written anywhere:
    /// the registry still works, it just leaves no record a restart can read.
    pub(crate) fn recording(
        audit: Audit,
        now: std::sync::Arc<dyn Fn() -> u64 + Send + Sync>,
    ) -> Self {
        Self {
            audit: Some(audit),
            now,
            ..Self::new()
        }
    }

    /// Record which workspace owns a device's channel before any follow is served.
    ///
    /// Task 8 calls this with the owner resolved from `DeviceRegistry::get_for` at connect time;
    /// until then the legacy open path records this store's local sentinel instead. The map is
    /// small, in-process, and never serialized.
    // Task 8 wires the only production caller; until then the ownership tests exercise it.
    pub(crate) fn admit_for(&self, device_id: &str, workspace: &WorkspaceId) {
        lock(&self.owners).insert(device_id.to_owned(), *workspace);
    }

    /// The deepest any outbound queue has been since the console started.
    pub(crate) fn peak_queued_frames(&self) -> usize {
        self.peak_queued.load(Ordering::Relaxed)
    }

    /// Record the version a device announced on its channel URL.
    ///
    /// The version is metadata the device volunteers; a device that sends none simply has none, which
    /// the operator's list shows as unknown rather than guessing from the install.
    pub(crate) fn announce_version(&self, device_id: &str, version: &str) {
        lock(&self.versions).insert(device_id.to_owned(), version.to_owned());
    }

    /// Record how the attempt before this channel ended.
    pub(crate) fn announce_retry(&self, device_id: &str, note: RetryNote) {
        lock(&self.retries).insert(device_id.to_owned(), note);
    }

    /// How the attempt before the last one ended, if the device has said.
    pub(crate) fn retry(&self, device_id: &str) -> Option<RetryNote> {
        lock(&self.retries).get(device_id).cloned()
    }

    /// Record the name the device announced on its channel URL, when the registry has none.
    pub(crate) fn announce_name(&self, device_id: &str, name: &str) {
        lock(&self.names).insert(device_id.to_owned(), name.to_owned());
    }

    /// The name the device announced, if it did.
    pub(crate) fn name(&self, device_id: &str) -> Option<String> {
        lock(&self.names).get(device_id).cloned()
    }

    /// The version the device announced, if it did.
    pub(crate) fn version(&self, device_id: &str) -> Option<String> {
        lock(&self.versions).get(device_id).cloned()
    }

    /// Record the capabilities a device announced in its host frame.
    pub(crate) fn announce_caps(&self, device_id: &str, caps: Vec<String>) {
        lock(&self.caps).insert(device_id.to_owned(), caps);
    }

    /// Whether the device announced a capability by name.
    pub(crate) fn has_cap(&self, device_id: &str, cap: &str) -> bool {
        lock(&self.caps)
            .get(device_id)
            .is_some_and(|caps| caps.iter().any(|name| name == cap))
    }

    /// Whether a frame arrived on the live channel within [`PRESENCE_WINDOW`].
    ///
    /// **A SOCKET IS A CONNECTION, NOT PRESENCE.** The console used to answer this by asking whether
    /// a channel existed, so a half-open TCP connection to a sleeping machine kept claiming it was
    /// there (measured on DESKTOP-14RJCR8, offline on the tailnet for 7+ minutes while `/fleet`
    /// served `"online": true`). The device reports every [`DEVICE_REPORT_INTERVAL`], so a channel
    /// that has sent nothing for 2.5 reports is offline even though its socket still exists.
    fn online(&self, device_id: &str) -> bool {
        let now = (self.now)();
        let window_ms = PRESENCE_WINDOW.as_millis() as u64;
        lock(&self.live).get(device_id).is_some_and(|channel| {
            channel
                .last_frame_ms
                .is_some_and(|at| now.saturating_sub(at) <= window_ms)
        })
    }

    /// Whether the channel owned by `workspace` sent a frame within [`PRESENCE_WINDOW`].
    ///
    /// Presence is one fact per (workspace, device): a channel's owner is recorded at connect from
    /// the device registry row, never from a frame, so a workspace that does not own the channel
    /// reads it exactly like an unknown device. A channel with no recorded owner is the legacy
    /// in-memory case and is adopted into this store's own namespace, the rule [`Self::open`] uses.
    pub(crate) fn online_for(&self, workspace: &WorkspaceId, device_id: &str) -> bool {
        let owner = *lock(&self.owners)
            .entry(device_id.to_owned())
            .or_insert(self.local);
        owner == *workspace && self.online(device_id)
    }

    /// When the console last saw a frame from this device, or `None` when it has seen none since it
    /// started.
    ///
    /// This is the moment `/fleet` serves as `last_frame_ms`, and the page's "seen 7m ago" reads it.
    /// A device the console never heard has no moment, so the key is omitted rather than defaulted
    /// to zero or to the time the socket opened.
    pub(crate) fn last_frame(&self, device_id: &str) -> Option<u64> {
        lock(&self.last_frames).get(device_id).copied()
    }

    /// The service names the device's live channel registered in `workspace`, sorted.
    ///
    /// Empty when the channel is not online: a socket silent past [`PRESENCE_WINDOW`] is not
    /// evidence that its services are still served, so the claim expires with the presence and the
    /// stale row is dropped here rather than kept until the socket finally closes. A device that
    /// comes back registers again.
    pub(crate) fn services(&self, workspace: &WorkspaceId, device_id: &str) -> Vec<ServiceName> {
        let online = self.online_for(workspace, device_id);
        let mut directory = lock(&self.directory);
        if !online {
            directory.remove(workspace, device_id);
            return Vec::new();
        }
        directory
            .list(workspace, device_id)
            .into_iter()
            .cloned()
            .collect()
    }

    /// The online devices in `workspace` that registered `name`, sorted.
    ///
    /// This is A4's routing answer: a service name resolves to device ids inside one workspace and
    /// nowhere else. A row whose channel is not online is dropped first - presence is the evidence
    /// the service is still served - so a stale row can never route a call. The caller still decides
    /// which of the devices its credential may reach, and refuses an ambiguous name rather than
    /// picking one.
    pub(crate) fn route_service(&self, workspace: &WorkspaceId, name: &ServiceName) -> Vec<String> {
        let holders: Vec<String> = lock(&self.directory)
            .holders(workspace, name)
            .into_iter()
            .map(str::to_owned)
            .collect();
        let mut routed = Vec::new();
        for device_id in holders {
            if self.online_for(workspace, &device_id) {
                routed.push(device_id);
            } else {
                // A half-open socket is not serving its names: forget the row, never route to it.
                lock(&self.directory).remove(workspace, &device_id);
            }
        }
        routed
    }

    /// The peer door's one lookup: `name`'s online holders in `workspace`, kept only when
    /// `admits` says this caller may reach that device.
    ///
    /// Presence is read first through [`Self::route_service`], so a half-open socket is never a
    /// candidate; the admission rule is then applied under the directory's own lock. The
    /// workspace key is the caller's console workspace, so another workspace's row is never a
    /// candidate. An unadmitted holder is `Unknown`, exactly like a name nobody serves: the door
    /// answers one bare refusal for both and never names what it did not admit.
    pub(crate) fn resolve_peer<F>(
        &self,
        workspace: &WorkspaceId,
        name: &ServiceName,
        admits: F,
    ) -> crate::directory::D2dResolution
    where
        F: Fn(&str) -> bool,
    {
        let holders = self.route_service(workspace, name);
        let online: std::collections::BTreeSet<&str> = holders.iter().map(String::as_str).collect();
        lock(&self.directory).resolve_admitted(workspace, name, |device_id| {
            online.contains(device_id) && admits(device_id)
        })
    }

    /// Note that a frame arrived on the channel `generation` opened.
    ///
    /// Any frame counts — a host report, an answer, a ping — because presence is transport-level:
    /// the device spoke, whatever it said. The generation is the guard: a replaced socket can still
    /// deliver a frame while it closes, and that frame must not prove the replacement alive.
    fn record_frame(&self, device_id: &str, generation: u64) {
        let at = (self.now)();
        let mut live = lock(&self.live);
        let Some(channel) = live.get_mut(device_id) else {
            return;
        };
        if channel.generation != generation {
            return;
        }
        channel.last_frame_ms = Some(at);
        lock(&self.last_frames).insert(device_id.to_owned(), at);
    }

    /// Open a terminal subscription on a device's channel for the local workspace.
    ///
    /// The legacy wrapper supplies this store's own namespace on both open and subscribe, so its
    /// path is byte-for-byte the old one until Task 8 serves foreign callers through
    /// [`Self::subscribe_for`].
    #[allow(dead_code)] // legacy local-namespace stream wrapper
    pub(crate) async fn subscribe(
        &self,
        device_id: &str,
        session_id: &str,
        from: u64,
        mcp: Value,
        auth: &RequestAuth<'_>,
        trace: &str,
    ) -> Result<(u64, mpsc::Receiver<Value>, Reply), RequestError> {
        self.subscribe_for(device_id, session_id, from, mcp, auth, trace, &self.local)
            .await
            .map_err(|denied| match denied {
                // Unreachable: the legacy open path records this store's local owner, so the guard
                // cannot deny the local wrapper. Task 8 maps the workspace arm to WS_STREAM_DENIED.
                StreamDenied::WorkspaceDenied(_) => RequestError::Offline,
                StreamDenied::Request(error) => error,
            })
    }

    /// Close a device's live channel, because the operator revoked it.
    ///
    /// The socket is asked to close and then removed from the registry, which fails every request
    /// waiting on it. A device that reconnects is refused by the registry's token check: removing the
    /// registration is what makes the revocation stick, this is what makes it immediate.
    pub(crate) fn disconnect(&self, device_id: &str) {
        let removed = lock(&self.live).remove(device_id);
        if let Some(live) = removed {
            // The serve loop treats a full queue as "already wedged" and closes on its own bound.
            let _ = live
                .outbound
                .try_send(Outbound::Close("the operator revoked this device"));
            // Pending includes frames already accepted by the socket; their outcome is unknown.
            for (_, sender) in lock(&live.pending).drain() {
                let _ = sender.send(Err(RequestError::Disconnected));
            }
        }
        lock(&self.versions).remove(device_id);
        lock(&self.names).remove(device_id);
        // A revoked device serves nothing: its registration goes with the channel.
        let owner = lock(&self.owners)
            .get(device_id)
            .copied()
            .unwrap_or(self.local);
        lock(&self.directory).remove(&owner, device_id);
        // A removed device's last-seen moment belonged to a registration that no longer exists; a
        // later registration under the same key must not inherit it.
        lock(&self.last_frames).remove(device_id);
        // A revoked device is owed nothing and has applied nothing this registry still knows: the
        // next join offers the current epoch again, and the ledger keeps no entry per dead id.
        lock(&self.control).forget(device_id);
    }

    /// Register a socket as the device's live channel, replacing and closing any predecessor.
    ///
    /// **THE JOIN IS A LINE, NOT A MEMORY.** The moment this channel becomes the live one is what
    /// the fleet subtracts the previous `device.left` from, so it is recorded where a restart can
    /// read it. A replacement writes a second `device.joined` with no `device.left` between: the
    /// device was up the whole time, and the derivation reads that as no absence.
    async fn open(&self, device_id: &str) -> OpenChannel {
        // A channel the legacy path opens belongs to this store's namespace. A real owner recorded
        // by Task 8 survives a reconnect, so a re-open never reclassifies an admitted device.
        let owner = *lock(&self.owners)
            .entry(device_id.to_owned())
            .or_insert(self.local);
        let joined_at = (self.now)();
        let generation = self.next_generation.fetch_add(1, Ordering::Relaxed);
        let (outbound, commands) = mpsc::channel(CHANNEL_CAPACITY);
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));

        let replaced = {
            let mut live = lock(&self.live);
            live.insert(
                device_id.to_owned(),
                Live {
                    generation,
                    joined_at_ms: joined_at,
                    outbound,
                    pending: pending.clone(),
                    last_frame_ms: None,
                },
            )
        };

        if let Some(replaced) = replaced {
            // Fail the old requests now; the old socket is closed by its own task. A full queue
            // means that task is already stuck in a send and will close on its own send bound.
            lock(&replaced.pending).clear();
            let _ = replaced
                .outbound
                .try_send(Outbound::Close("replaced by a new channel"));
        }

        // A registration belongs to the channel that made it. The replacement starts with none and
        // its own frame fills them in; the old socket's late frame is refused by the generation
        // guard above, so it cannot put them back.
        lock(&self.directory).remove(&owner, device_id);

        self.changed.notify_waiters();
        // A gap belongs to the join that carried it; the new generation starts with no claim.
        lock(&self.device_gaps).remove(device_id);
        self.record_boundary(device_id, audit::DEVICE_JOINED, joined_at)
            .await;

        OpenChannel {
            generation,
            commands,
            pending,
        }
    }

    /// Forget the channel if it is still the one this task opened, and record that it left.
    ///
    /// A replaced channel never reaches the record: its generation is not the live one any more, and
    /// the replacement already announced the join that says the device stayed up.
    async fn close(&self, device_id: &str, generation: u64, pending: &Pending) {
        let left_at = (self.now)();
        let closed = {
            let mut live = lock(&self.live);
            let closed = live.get(device_id).map(|channel| channel.generation) == Some(generation);
            if closed {
                live.remove(device_id);
            }
            closed
        };
        self.changed.notify_waiters();
        // Remove the channel before clearing its waiters, so a request cannot find the dying channel
        // and register a waiter nobody will drop. The audit write comes after the waiters are told.
        lock(pending).clear();
        if closed {
            // The channel that registered these services is gone; a row that outlived it would
            // resolve a name to a machine that is not serving it.
            let owner = lock(&self.owners)
                .get(device_id)
                .copied()
                .unwrap_or(self.local);
            lock(&self.directory).remove(&owner, device_id);
            // An owed fact for a channel that is gone is not stuck, it is offline: the next join
            // offers the workspace's current epoch again. The applied record goes with the
            // registration that reported it, so the ledger does not grow one row per dead id.
            lock(&self.control).forget(device_id);
            self.record_boundary(device_id, audit::DEVICE_LEFT, left_at)
                .await;
        }
    }

    /// Append one channel boundary to the audit, when the console gave the registry a sink.
    ///
    /// `kind: "device"` (not `mcp`), `caller: "console"` and the event in `tool`: the page's
    /// client-call rule sees the console and never counts it, and the timeline drops the marker.
    async fn record_boundary(&self, device_id: &str, tool: &'static str, ts_ms: u64) {
        let Some(audit) = &self.audit else {
            return;
        };
        audit
            .append(&audit::Entry {
                ts_ms,
                kind: "device",
                device_id: Some(device_id),
                status: 200,
                detail: None,
                tool: Some(tool),
                token_id: None,
                caller: Some(Caller::Console),
                trace: None,
                txn: None,
                machine_seq: None,
                actor: None,
            })
            .await;
    }
}

/// Counts one device's in-flight requests and releases the slot when dropped.
struct InFlight<'a> {
    registry: &'a ChannelRegistry,
    device_id: String,
}

impl<'a> InFlight<'a> {
    fn begin(registry: &'a ChannelRegistry, device_id: &str) -> Result<Self, RequestError> {
        let mut counts = lock(&registry.in_flight);
        let count = counts.entry(device_id.to_owned()).or_insert(0);
        if *count >= MAX_IN_FLIGHT_PER_DEVICE {
            return Err(RequestError::Busy);
        }
        *count += 1;
        Ok(Self {
            registry,
            device_id: device_id.to_owned(),
        })
    }
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        let mut counts = lock(&self.registry.in_flight);
        let empty = match counts.get_mut(&self.device_id) {
            Some(count) => {
                *count -= 1;
                *count == 0
            }
            None => false,
        };
        if empty {
            counts.remove(&self.device_id);
        }
    }
}

/// The receiver half a serving task keeps while its socket is live.
struct OpenChannel {
    generation: u64,
    commands: mpsc::Receiver<Outbound>,
    pending: Pending,
}

/// Removes a timed-out (or disconnected) request from the pending map. Without it, every timeout
/// would leave a sender behind until the channel closed.
struct PendingGuard {
    pending: Pending,
    id: u64,
}

/// Removes a subscription's sink when the subscription is not handed to its caller.
struct StreamSubscription<'a> {
    streams: &'a Mutex<HashMap<u64, mpsc::Sender<Value>>>,
    id: u64,
    armed: bool,
}

impl<'a> StreamSubscription<'a> {
    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for StreamSubscription<'_> {
    fn drop(&mut self) {
        if self.armed {
            lock(self.streams).remove(&self.id);
        }
    }
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        lock(&self.pending).remove(&self.id);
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

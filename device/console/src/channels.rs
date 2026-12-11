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

use axum::extract::ws::{close_code, CloseFrame, Message, WebSocket};
use serde_json::{json, Value};
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, oneshot, Notify};

use crate::audit::{self, parse_channel_gap_ms, Audit, Caller, DeviceGapClaim};
use crate::directory::ServiceDirectory;
use crate::grants::GrantEnvelope;
use crate::workspace::{WorkspaceId, WS_STREAM_DENIED};
use summrise_protocol::{
    EntryStreamFrame, EntryStreamUp, PrincipalCredential, ServiceName, ServiceRegistration,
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

/// How often a connected device reports on its channel.
///
/// The device's side is `device/device/src/console.rs`: it sends one host frame every 60 s, and the
/// first tick fires as the socket opens. The console keeps its own copy of that promise instead of
/// reading a value across the wire, so a device build cannot shorten the window it is judged by.
pub(crate) const DEVICE_REPORT_INTERVAL: Duration = Duration::from_secs(60);

/// How recently a frame must have arrived for a channel to count as online.
///
/// 150 s is **2.5 × the device's 60 s report**: two missed reports fit inside it, so one slow report
/// is not an outage, while a machine that has gone to sleep behind a half-open TCP connection stops
/// claiming presence after two and a half minutes. This is the whole of `online`: a socket that
/// exists but has been silent past this window is offline.
pub(crate) const PRESENCE_WINDOW: Duration =
    Duration::from_secs(DEVICE_REPORT_INTERVAL.as_secs() * 5 / 2);

/// How often an unapplied epoch fact is written again to a device that can apply it.
///
/// The delivery obligation is the < 60 s gate: a fact lost to a full queue or a reconnect is
/// re-sent every ten seconds, so one lost write costs at most one interval.
pub(crate) const CONTROL_RETRY_INTERVAL: Duration = Duration::from_secs(10);

/// How long an epoch fact may stay unapplied before it is counted stuck.
///
/// Stuck is not dropped: the fact is still owed and still retried. It is the visible state that
/// tells "the device is behind" from "the device ignored us".
pub(crate) const CONTROL_GATE: Duration = Duration::from_secs(60);

/// The most rows one [`PresenceView`] carries.
///
/// The registry itself has no cap - it holds whatever channels are live - so the view is what
/// defines the bound a page reads in one answer. A larger fleet sets `truncated` instead of
/// growing the answer without limit or dropping rows silently.
pub(crate) const MAX_PRESENCE_ROWS: usize = 1024;

/// One device's presence as its workspace reads it.
///
/// Every field is an observed fact or an honest absence: `online` is the workspace-owned channel's
/// frame inside [`PRESENCE_WINDOW`], `services` is empty unless it is online, and a moment the
/// console never saw is `None` rather than a zero or the socket's open time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PresenceRow {
    /// The device id.
    pub(crate) id: String,
    /// Whether this workspace owns the channel and a frame arrived inside the window.
    pub(crate) online: bool,
    /// When the console last saw a frame from it; it survives the channel, because it happened.
    pub(crate) last_frame_ms: Option<u64>,
    /// When the current silence started, from the audit's boundary pair, when one is attached.
    pub(crate) last_left_ms: Option<u64>,
    /// The names its live channel registered, sorted; empty unless `online`.
    pub(crate) services: Vec<ServiceName>,
    /// The epoch the device reported applying. Filled by C4-4; `None` until a device reports one.
    #[allow(dead_code)] // Part of the v1 row shape; C4-4 writes and C4-6 reads it.
    pub(crate) epoch: Option<u64>,
    /// When that epoch was confirmed. Filled by C4-4; `None` until a device reports one.
    #[allow(dead_code)] // Part of the v1 row shape; C4-4 writes and C4-6 reads it.
    pub(crate) epoch_confirmed_at_ms: Option<u64>,
}

/// One workspace's bounded presence read: the authority's whole answer, in one shape.
///
/// The request that produces it carries no workspace and no device id - the workspace is the
/// verified caller's - so there is nothing to widen and no id to probe another workspace with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PresenceView {
    /// The window every `online` in this view was judged by.
    #[allow(dead_code)] // Stated to the page by `/health`; kept so a row is self-describing.
    pub(crate) window_ms: u64,
    /// One row per device this workspace's channels know, sorted by id.
    pub(crate) devices: Vec<PresenceRow>,
    /// Whether more devices existed than [`MAX_PRESENCE_ROWS`], so rows were left out.
    pub(crate) truncated: bool,
}

impl PresenceView {
    /// The row for `id`, when this workspace's view carries one.
    ///
    /// A missing row is the same answer for a device that never connected, one owned by another
    /// workspace, and one cut by the bound: the view never distinguishes them.
    pub(crate) fn row(&self, id: &str) -> Option<&PresenceRow> {
        self.devices
            .binary_search_by(|row| row.id.as_str().cmp(id))
            .ok()
            .map(|index| &self.devices[index])
    }

    /// Attach the audit's open silences: the one presence-adjacent fact the channel registry does
    /// not keep in memory, read from the same fleet window the fleet answer already loads.
    pub(crate) fn with_last_lefts(mut self, last_lefts: &HashMap<String, u64>) -> Self {
        for row in &mut self.devices {
            row.last_left_ms = last_lefts.get(&row.id).copied();
        }
        self
    }
}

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

/// One epoch fact owed to a device: the newest signed control frame and when it was written.
#[derive(Debug)]
struct PendingControl {
    epoch: u64,
    frame: String,
    /// When this fact first became owed. The gate is measured from here, not from the last retry:
    /// a retry must not restart the clock that makes a stuck fact visible.
    since_ms: u64,
    /// When the console last put the frame on the device's queue, or tried and found it full.
    last_sent_ms: u64,
}

/// One revocation snapshot owed to a device: the newest signed frame and when it was written.
#[derive(Debug)]
struct PendingRevocation {
    epoch: u64,
    frame: String,
    /// When this fact first became owed; the stuck gate is measured from here.
    since_ms: u64,
    /// When the console last put the frame on the device's queue, or tried and found it full.
    last_sent_ms: u64,
}

/// What each device has applied and what it is still owed.
#[derive(Debug, Default)]
struct ControlDelivery {
    pending: HashMap<String, PendingControl>,
    applied: HashMap<String, u64>,
}

/// What each device has applied of the revocation snapshot and what it is still owed.
///
/// A separate epoch from the grant epoch, and a separate ledger: revoking one peer must not
/// invalidate every unrelated grant, and the two facts are acknowledged independently.
#[derive(Debug, Default)]
struct RevocationDelivery {
    pending: HashMap<String, PendingRevocation>,
    applied: HashMap<String, u64>,
}

/// Whether the epoch delivery obligation (acknowledgement and retry) is on.
///
/// On by default; `SUMMRISE_C4_CONTROL_ACK=0` is the documented rollback, leaving the console with
/// the old best-effort single write. The device's status member stays additive and ignored.
fn control_ack_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        !std::env::var_os("SUMMRISE_C4_CONTROL_ACK").is_some_and(|value| value == "0")
    })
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

    /// Record the host facts a device sent on its channel.
    pub(crate) fn announce_host(&self, device_id: &str, facts: serde_json::Value) {
        let caps: Vec<String> = facts
            .get("caps")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        self.announce_caps(device_id, caps);
        lock(&self.hosts).insert(device_id.to_owned(), facts);
    }

    /// The host facts the device last sent, if it has sent any.
    pub(crate) fn host(&self, device_id: &str) -> Option<serde_json::Value> {
        lock(&self.hosts).get(device_id).cloned()
    }

    /// Record the update story a device sent in its host frame.
    ///
    /// The section is opaque here: the console does not rename its fields, fill in a missing one or
    /// decide what an outcome means. It holds the device's own words for the page, and the newest
    /// frame replaces the previous story whole. A frame without the section is not stored as an
    /// empty one — a device that sends nothing must read as "never said", not "said nothing".
    pub(crate) fn announce_update(&self, device_id: &str, update: serde_json::Value) {
        if update.is_object() {
            lock(&self.updates).insert(device_id.to_owned(), update);
        }
    }

    /// The update story the device last sent, if it has sent one.
    pub(crate) fn update(&self, device_id: &str) -> Option<serde_json::Value> {
        lock(&self.updates).get(device_id).cloned()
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

    /// Record the control-state version a device advertised. An absence is an old device.
    pub(crate) fn announce_control_state(&self, device_id: &str, version: u32) {
        lock(&self.control_features).insert(device_id.to_owned(), version);
    }

    /// Whether this device asked for signed epoch facts.
    pub(crate) fn supports_control(&self, device_id: &str) -> bool {
        lock(&self.control_features)
            .get(device_id)
            .is_some_and(|version| *version >= 1)
    }

    /// Send one signed control frame to a device that advertised support. `false` means it is
    /// offline or old; the ledger keeps the fact and the retry writes it again.
    pub(crate) fn send_control(&self, device_id: &str, frame: String) -> bool {
        if !self.supports_control(device_id) {
            return false;
        }
        let live = lock(&self.live);
        match live.get(device_id) {
            Some(channel) => channel
                .outbound
                .try_send(Outbound::Control { frame })
                .is_ok(),
            None => false,
        }
    }

    /// Record the epoch a device reported applying, and clear the fact it satisfies.
    ///
    /// The report is the acknowledgement. It is recorded exactly, not as a maximum: a restarted
    /// device forgets its in-memory pin and reports lower, and the fact must then stay owed so the
    /// console sends it again instead of trusting an epoch the device no longer holds.
    pub(crate) fn record_applied_epoch(&self, device_id: &str, epoch: u64) {
        let mut delivery = lock(&self.control);
        delivery.applied.insert(device_id.to_owned(), epoch);
        if delivery
            .pending
            .get(device_id)
            .is_some_and(|pending| pending.epoch <= epoch)
        {
            delivery.pending.remove(device_id);
        }
    }

    /// The epoch a device last reported applying, if it reported one.
    // The observability slice (C4-6) reads this on /fleet; the ledger tests read it today.
    #[allow(dead_code)]
    pub(crate) fn applied_epoch(&self, device_id: &str) -> Option<u64> {
        lock(&self.control).applied.get(device_id).copied()
    }

    /// How many epoch facts are still owed to a device.
    pub(crate) fn control_pending(&self) -> usize {
        lock(&self.control).pending.len()
    }

    /// How many owed facts have waited past [`CONTROL_GATE`]: visible, never silently dropped.
    pub(crate) fn control_stuck(&self, now_ms: u64) -> usize {
        let gate = CONTROL_GATE.as_millis() as u64;
        lock(&self.control)
            .pending
            .values()
            .filter(|pending| now_ms.saturating_sub(pending.since_ms) >= gate)
            .count()
    }

    /// Owe a device the newest epoch fact, and write it now when the device can take it.
    ///
    /// The one path both a bump and a join take: a newer fact replaces an older one, the same fact
    /// keeps its clock (a reconnect is not a new obligation), and a full queue keeps it pending
    /// for [`Self::retry_pending_control`] instead of losing it.
    pub(crate) fn offer_epoch(&self, device_id: &str, epoch: u64, frame: String) {
        let now = (self.now)();
        {
            let mut delivery = lock(&self.control);
            match delivery.pending.get(device_id) {
                Some(pending) if pending.epoch == epoch => {}
                Some(pending) if pending.epoch > epoch => return,
                _ => {
                    delivery.pending.insert(
                        device_id.to_owned(),
                        PendingControl {
                            epoch,
                            frame,
                            since_ms: now,
                            last_sent_ms: now,
                        },
                    );
                }
            }
        }
        self.send_pending_control(device_id, now);
    }

    /// Tell every device of `workspace` about `epoch`.
    ///
    /// Every bump site calls this one helper: the bump is the revocation and the broadcast is how
    /// a connected device learns it inside the gate instead of at its next reconnect.
    pub(crate) fn broadcast_epoch(&self, workspace: &WorkspaceId, epoch: u64, frame: String) {
        let devices: Vec<String> = lock(&self.live).keys().cloned().collect();
        for device_id in devices {
            if self.owned_by(&device_id, workspace) {
                self.offer_epoch(&device_id, epoch, frame.clone());
            }
        }
    }

    /// Whether `workspace` owns this device's channel. An unadmitted channel is this store's own.
    fn owned_by(&self, device_id: &str, workspace: &WorkspaceId) -> bool {
        match lock(&self.owners).get(device_id) {
            Some(owner) => owner == workspace,
            None => true,
        }
    }

    /// Write a device's owed fact if it advertised control state; keep it otherwise.
    fn send_pending_control(&self, device_id: &str, now_ms: u64) -> bool {
        if !self.supports_control(device_id) {
            return false;
        }
        let frame = {
            let mut delivery = lock(&self.control);
            let Some(pending) = delivery.pending.get_mut(device_id) else {
                return false;
            };
            pending.last_sent_ms = now_ms;
            pending.frame.clone()
        };
        self.send_control(device_id, frame)
    }

    /// Re-send every owed fact whose last write is a full [`CONTROL_RETRY_INTERVAL`] old.
    ///
    /// The one interval task calls it; a test calls it with an injected clock and never sleeps.
    /// Answers how many facts it wrote again. `SUMMRISE_C4_CONTROL_ACK=0` is the rollback: no
    /// retry, each fact written once as before.
    pub(crate) fn retry_pending_control(&self, now_ms: u64) -> usize {
        if !control_ack_enabled() {
            return 0;
        }
        let interval = CONTROL_RETRY_INTERVAL.as_millis() as u64;
        let due: Vec<String> = lock(&self.control)
            .pending
            .iter()
            .filter(|(_, pending)| now_ms.saturating_sub(pending.last_sent_ms) >= interval)
            .map(|(device_id, _)| device_id.clone())
            .collect();
        let mut sent = 0;
        for device_id in due {
            if self.online(&device_id) && self.send_pending_control(&device_id, now_ms) {
                sent += 1;
            }
        }
        sent
    }

    /// Record the revocation version a device advertised. An absence is an old device.
    pub(crate) fn announce_revocations(&self, device_id: &str, version: u32) {
        lock(&self.revocation_features).insert(device_id.to_owned(), version);
    }

    /// Whether this device asked for signed revocation snapshots.
    pub(crate) fn supports_revocations(&self, device_id: &str) -> bool {
        lock(&self.revocation_features)
            .get(device_id)
            .is_some_and(|version| *version >= 1)
    }

    /// Send one signed revocation frame to a device that advertised support. `false` means it is
    /// offline or old; the ledger keeps the fact and the retry writes it again.
    pub(crate) fn send_revocation(&self, device_id: &str, frame: String) -> bool {
        if !self.supports_revocations(device_id) {
            return false;
        }
        let live = lock(&self.live);
        match live.get(device_id) {
            Some(channel) => channel
                .outbound
                .try_send(Outbound::Control { frame })
                .is_ok(),
            None => false,
        }
    }

    /// Record the revocation epoch a device reported applying, and clear the fact it satisfies.
    pub(crate) fn record_applied_revocation_epoch(&self, device_id: &str, epoch: u64) {
        let mut delivery = lock(&self.revocation);
        delivery.applied.insert(device_id.to_owned(), epoch);
        if delivery
            .pending
            .get(device_id)
            .is_some_and(|pending| pending.epoch <= epoch)
        {
            delivery.pending.remove(device_id);
        }
    }

    /// How many revocation snapshots are still owed to a device.
    pub(crate) fn revocation_pending(&self) -> usize {
        lock(&self.revocation).pending.len()
    }

    /// How many owed snapshots have waited past [`CONTROL_GATE`]: visible, never silently dropped.
    pub(crate) fn revocation_stuck(&self, now_ms: u64) -> usize {
        let gate = CONTROL_GATE.as_millis() as u64;
        lock(&self.revocation)
            .pending
            .values()
            .filter(|pending| now_ms.saturating_sub(pending.since_ms) >= gate)
            .count()
    }

    /// Owe a device the newest revocation snapshot, and write it now when the device can take it.
    pub(crate) fn offer_revocation(&self, device_id: &str, epoch: u64, frame: String) {
        let now = (self.now)();
        {
            let mut delivery = lock(&self.revocation);
            match delivery.pending.get(device_id) {
                Some(pending) if pending.epoch == epoch => {}
                Some(pending) if pending.epoch > epoch => return,
                _ => {
                    delivery.pending.insert(
                        device_id.to_owned(),
                        PendingRevocation {
                            epoch,
                            frame,
                            since_ms: now,
                            last_sent_ms: now,
                        },
                    );
                }
            }
        }
        self.send_pending_revocation(device_id, now);
    }

    /// Tell every device of `workspace` about `epoch`.
    pub(crate) fn broadcast_revocation(&self, workspace: &WorkspaceId, epoch: u64, frame: String) {
        let devices: Vec<String> = lock(&self.live).keys().cloned().collect();
        for device_id in devices {
            if self.owned_by(&device_id, workspace) {
                self.offer_revocation(&device_id, epoch, frame.clone());
            }
        }
    }

    /// Write a device's owed snapshot if it advertised support; keep it otherwise.
    fn send_pending_revocation(&self, device_id: &str, now_ms: u64) -> bool {
        if !self.supports_revocations(device_id) {
            return false;
        }
        let frame = {
            let mut delivery = lock(&self.revocation);
            let Some(pending) = delivery.pending.get_mut(device_id) else {
                return false;
            };
            pending.last_sent_ms = now_ms;
            pending.frame.clone()
        };
        self.send_revocation(device_id, frame)
    }

    /// Re-send every owed snapshot whose last write is a full [`CONTROL_RETRY_INTERVAL`] old.
    pub(crate) fn retry_pending_revocations(&self, now_ms: u64) -> usize {
        if !control_ack_enabled() {
            return 0;
        }
        let interval = CONTROL_RETRY_INTERVAL.as_millis() as u64;
        let due: Vec<String> = lock(&self.revocation)
            .pending
            .iter()
            .filter(|(_, pending)| now_ms.saturating_sub(pending.last_sent_ms) >= interval)
            .map(|(device_id, _)| device_id.clone())
            .collect();
        let mut sent = 0;
        for device_id in due {
            if self.online(&device_id) && self.send_pending_revocation(&device_id, now_ms) {
                sent += 1;
            }
        }
        sent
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

    /// One workspace's presence view: the fleet-wide read of the presence authority.
    ///
    /// Only channels this workspace owns are read, so a device of another workspace is absent
    /// exactly like one that does not exist - never a row marked offline, which would confirm it
    /// exists somewhere. A row's services are its online registration and nothing else: an offline
    /// channel's directory row is dropped here, the same read-time rule [`Self::services`] and
    /// [`Self::route_service`] apply. The answer is bounded by [`MAX_PRESENCE_ROWS`]; a larger
    /// fleet says so with `truncated` rather than growing or silently dropping rows.
    pub(crate) fn presence_view(&self, workspace: &WorkspaceId) -> PresenceView {
        self.presence_view_capped(workspace, MAX_PRESENCE_ROWS)
    }

    /// [`Self::presence_view`] with the row bound injected, so a test proves the cut without
    /// building a thousand channels.
    fn presence_view_capped(&self, workspace: &WorkspaceId, cap: usize) -> PresenceView {
        let window_ms = PRESENCE_WINDOW.as_millis() as u64;
        // The owner map is the registry's device set: it is written at connect from the verified
        // registry row and never from a frame. Sorted so the answer (and the cut) is deterministic.
        let mut ids: Vec<String> = lock(&self.owners)
            .iter()
            .filter(|(_, owner)| *owner == workspace)
            .map(|(device_id, _)| device_id.clone())
            .collect();
        ids.sort();
        let truncated = ids.len() > cap;
        ids.truncate(cap);

        let mut devices = Vec::with_capacity(ids.len());
        for device_id in ids {
            // Re-read the owner: a reconnect may have moved the id to another workspace since the
            // candidate list was taken, and then this workspace does not own its channel - so the
            // id is left out of the answer entirely, never listed as this workspace's offline row.
            if lock(&self.owners).get(&device_id) != Some(workspace) {
                continue;
            }
            // The same authority [`Self::online_for`] is: the owner re-read above already left
            // only this workspace's ids, and presence is the frame window on the live channel.
            let online = self.online_for(workspace, &device_id);
            // The one services read: online it is the registration, offline the stale row expires
            // here. The id is already this workspace's, so the read cannot cross a workspace.
            let services = self.services(workspace, &device_id);
            devices.push(PresenceRow {
                last_frame_ms: lock(&self.last_frames).get(&device_id).copied(),
                last_left_ms: None,
                id: device_id,
                online,
                services,
                epoch: None,
                epoch_confirmed_at_ms: None,
            });
        }
        PresenceView {
            window_ms,
            devices,
            truncated,
        }
    }

    /// Record the services a frame from `generation`'s channel registered.
    ///
    /// The live generation is the guard, like [`Self::record_frame`]'s: a frame racing in from a
    /// socket that has already been replaced cannot register for the replacement. A registration
    /// the directory's ceilings refuse is logged and changes nothing.
    fn register_services(&self, device_id: &str, generation: u64, names: &[ServiceName]) {
        // The live lock is held across the directory write so a replacement cannot slip between
        // "this generation is live" and "store its names": [`Self::open`] takes the same lock to
        // replace the channel and clear the row, so either this registration lands first (and the
        // open clears it) or the open lands first (and this returns).
        let live = lock(&self.live);
        match live.get(device_id) {
            Some(channel) if channel.generation == generation => {}
            _ => return,
        }
        // The row belongs to the workspace that owns the channel, recorded at connect from the
        // registry - never to a workspace the frame could name.
        let owner = lock(&self.owners)
            .get(device_id)
            .copied()
            .unwrap_or(self.local);
        if let Err(error) = lock(&self.directory).replace(&owner, device_id, names) {
            eprintln!("summrise-console: refused {device_id}'s service registration: {error:?}");
        }
    }

    /// The sequence a reopening subscription should ask the device for: one after the last row
    /// this console saw, or [`u64::MAX`] when it has seen none (a first connect is live-only).
    fn events_from(&self, device_id: &str) -> u64 {
        lock(&self.event_seqs)
            .get(device_id)
            .map_or(u64::MAX, |seq| seq.saturating_add(1))
    }

    /// Remember the last journal sequence a device pushed, so its next channel resumes after it.
    ///
    /// The sequence is monotonic, so a late frame from a replaced socket cannot move the cursor
    /// backwards.
    fn record_event_seq(&self, device_id: &str, seq: u64) {
        let mut seqs = lock(&self.event_seqs);
        let entry = seqs.entry(device_id.to_owned()).or_insert(seq);
        if *entry < seq {
            *entry = seq;
        }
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

    /// Claim a device-reported gap for one join generation, at most once.
    ///
    /// The live generation is the guard: a frame racing in from a socket that has been replaced
    /// cannot claim a gap for the new one. A second frame on the same socket cannot revise the
    /// first measurement, and a new join clears the old claim in [`Self::open`].
    pub(crate) fn record_channel_gap(&self, device_id: &str, generation: u64, gap_ms: u64) {
        let joined_at_ms = {
            let live = lock(&self.live);
            match live.get(device_id) {
                Some(channel) if channel.generation == generation => channel.joined_at_ms,
                _ => return,
            }
        };
        let mut claims = lock(&self.device_gaps);
        if claims
            .get(device_id)
            .is_some_and(|claim| claim.generation == generation)
        {
            return;
        }
        claims.insert(
            device_id.to_owned(),
            DeviceGapClaim {
                generation,
                gap_ms,
                joined_at_ms,
            },
        );
    }

    /// The current device claims, for a fleet read to merge with the audit's own pairs.
    pub(crate) fn device_gaps(&self) -> HashMap<String, DeviceGapClaim> {
        lock(&self.device_gaps).clone()
    }

    /// Serve one upgraded socket until it closes or is replaced.
    pub(crate) async fn serve(&self, device_id: String, mut socket: WebSocket) {
        let mut open = self.open(&device_id).await;

        // Subscribe to the device's own journal before serving requests: every session event the
        // device publishes arrives as a `{"evt":...}` frame and is relayed to the page's stream.
        // A first connect is live-only; a reconnect resumes one past the last row this console saw,
        // so the rows written while the socket was down are not lost. A cursor retention has passed
        // is answered by the device with a reset frame.
        let events_id = self.next_request.fetch_add(1, Ordering::SeqCst);
        let from_seq = self.events_from(&device_id);
        let subscribe =
            serde_json::to_string(&summrise_protocol::Frame::events(events_id, from_seq))
                .expect("the frame serializes");
        if socket.send(Message::Text(subscribe)).await.is_err() {
            self.close(&device_id, open.generation, &open.pending).await;
            return;
        }

        // Stream frames do not fit the unary command queue: a spawned stream task sends each
        // frame into this pump, and the select below writes it on the same socket. Capacity is
        // the channel capacity (ruling C1(A): 64), so a fast inner stream is bounded by backpressure
        // rather than by an unbounded buffer.
        let (pump_tx, mut pump_rx) = mpsc::channel::<(u64, PumpItem)>(CHANNEL_CAPACITY);
        // One registration per open stream: the feed its upstream frames ask and its cursor.
        let mut registrations: HashMap<u64, StreamRegistration> = HashMap::new();
        // Stream tasks spawned by this channel, aborted when the socket ends.
        let mut tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();

        loop {
            tokio::select! {
                command = open.commands.recv() => match command {
                    Some(Outbound::Text { id, frame, accepted }) => {
                        // A request that already gave up must not be written to the device late.
                        if !lock(&open.pending).contains_key(&id) {
                            let _ = accepted.send(Err(RequestError::SendTimeout));
                            continue;
                        }
                        match tokio::time::timeout(self.send_timeout, socket.send(Message::Text(frame))).await {
                            Ok(Ok(())) => {
                                let _ = accepted.send(Ok(()));
                            }
                            Ok(Err(_)) => {
                                // A send error does not prove that no bytes reached the device.
                                let _ = accepted.send(Err(RequestError::Disconnected));
                                break;
                            }
                            Err(_) => {
                                // The socket did not finish accepting the frame inside the bound.
                                let _ = accepted.send(Err(RequestError::SendTimeout));
                                break;
                            }
                        }
                    }
                    Some(Outbound::Close(reason)) => {
                        let frame = CloseFrame {
                            code: close_code::AGAIN,
                            reason: reason.into(),
                        };
                        let _ = socket.send(Message::Close(Some(frame))).await;
                        break;
                    }
                    Some(Outbound::Control { frame }) => {
                        // A control frame is not a call: no pending waiter and no answer to read.
                        if socket.send(Message::Text(frame)).await.is_err() {
                            break;
                        }
                    }
                    None => break,
                },
                pumped = pump_rx.recv() => match pumped {
                    Some((id, PumpItem::Stream(frame))) => {
                        // A terminal frame closes its registration; the id is not reused by
                        // this stream after it.
                        let terminal = frame.kind != summrise_protocol::StreamKind::Chunk;
                        let text = serde_json::to_string(&summrise_protocol::Frame::entry_stream(id, frame))
                            .expect("the frame serializes");
                        if socket.send(Message::Text(text)).await.is_err() {
                            break;
                        }
                        if terminal {
                            registrations.remove(&id);
                        }
                    }
                    Some((id, PumpItem::Reply(reply))) => {
                        registrations.remove(&id);
                        let text = json!({ "id": id, "entry_reply": reply }).to_string();
                        if socket.send(Message::Text(text)).await.is_err() {
                            break;
                        }
                    }
                    // All senders gone would mean this channel's stream tasks ended; the
                    // channel's own sender is still held here, so this ends the loop only if
                    // that changes.
                    None => break,
                },
                incoming = socket.recv() => match incoming {
                    Some(Ok(message)) => {
                        // Every inbound frame is evidence the device is there: the host report, an
                        // answer, a ping. Record it before the content is parsed, so a malformed
                        // frame still proves the socket is alive.
                        self.record_frame(&device_id, open.generation);
                        if let Message::Text(text) = message {
                            // The entry stream half is intercepted first: a stream call is
                            // spawned into the pump, an upstream frame goes to the receive arm,
                            // and neither is handed to the unary answer parser.
                            match self
                                .entry_ingress(
                                    &device_id,
                                    &text,
                                    &pump_tx,
                                    &mut registrations,
                                    &mut tasks,
                                )
                                .await
                            {
                                EntryIngress::Handled => continue,
                                EntryIngress::PassThrough => {}
                            }
                            // An entry call is the device asking this console a question, not an
                            // answer to one: reply on the same socket, correlated by the frame id,
                            // and never hand it to the answer parser.
                            if let Some(reply) = self.entry_answer(&device_id, &text).await {
                                if socket.send(Message::Text(reply)).await.is_err() {
                                    break;
                                }
                                continue;
                            }
                            if let Some(frame) = deliver(&open.pending, &self.streams, &text) {
                                if let Some(gap_ms) = frame.gap_ms {
                                    self.record_channel_gap(&device_id, open.generation, gap_ms);
                                }
                                if let Some(facts) = frame.host {
                                    self.announce_host(&device_id, facts);
                                }
                                if frame.status {
                                    if let Some(epoch) = frame.epoch {
                                        self.record_applied_epoch(&device_id, epoch);
                                    }
                                    if let Some(epoch) = frame.revocation_epoch {
                                        self.record_applied_revocation_epoch(&device_id, epoch);
                                    }
                                    match frame.control_state {
                                        // The device can apply a fact now: write the one owed.
                                        Some(version) => {
                                            self.announce_control_state(&device_id, version);
                                            self.send_pending_control(&device_id, (self.now)());
                                        }
                                        // An old device can never apply one; do not count it
                                        // stuck for ever. A later join re-offers the epoch.
                                        None => {
                                            lock(&self.control).pending.remove(&device_id);
                                        }
                                    }
                                    match frame.revocation_state {
                                        // The device can apply a snapshot now: write the one owed.
                                        Some(version) => {
                                            self.announce_revocations(&device_id, version);
                                            self.send_pending_revocation(
                                                &device_id,
                                                (self.now)(),
                                            );
                                        }
                                        // An old device can never apply one; do not count it
                                        // stuck for ever. A later join re-offers the snapshot.
                                        None => {
                                            lock(&self.revocation).pending.remove(&device_id);
                                        }
                                    }
                                }
                                if let Some(services) = frame.services {
                                    self.register_services(&device_id, open.generation, &services);
                                }
                                if let Some(update) = frame.update {
                                    self.announce_update(&device_id, update);
                                }
                                if let Some(reset) = frame.reset {
                                    // Retention took a range the page can no longer replay from
                                    // the journal; the reset names what is missing, so the page
                                    // can refetch rather than silently show a gap.
                                    let value = json!({
                                        "device_reset": { "device": device_id, "reset": reset }
                                    });
                                    if let Some(audit) = &self.audit {
                                        audit.publish(value);
                                    }
                                }
                                if let Some(event) = frame.events {
                                    if let Some(seq) =
                                        event.pointer("/event/seq").and_then(Value::as_u64)
                                    {
                                        self.record_event_seq(&device_id, seq);
                                    }
                                    // A call this console proxied is already a row from its own
                                    // audit; the device's half of the same call is the journal's
                                    // record, not a second row on the page. Every other call event
                                    // — the panel's, a mesh peer's, a direct loopback client's — is
                                    // work only the journal knows about, so it is relayed.
                                    let call = event.get("call").is_some()
                                        || event
                                            .get("event")
                                            .and_then(|envelope| envelope.get("type"))
                                            .and_then(Value::as_str)
                                            .is_some_and(|kind| kind.starts_with("call."));
                                    if call && !self.relays_call(&event) {
                                        continue;
                                    }
                                    let value = json!({
                                        "device_event": { "device": device_id, "event": event }
                                    });
                                    // The audit owns the live broadcast and the page's bounded
                                    // reconnect buffer; the channel is only the producer.
                                    if let Some(audit) = &self.audit {
                                        audit.publish(value);
                                    }
                                }
                            }
                        }
                    }
                    Some(Err(_)) | None => break,
                },
            }
        }

        // The socket is gone: no stream frame can be delivered any more, so the stream tasks
        // are aborted (dropping their inner responses) rather than left to hold the pump.
        for task in tasks {
            task.abort();
        }

        // Close first, then fail whatever this channel was waiting for. Removing the channel from
        // the registry before clearing its pending set closes the window in which a request could
        // find the dying channel and register a waiter whose sender then nobody drops. The close
        // also writes the `device.left` line the fleet needs, after the pending set is cleared so no
        // waiter waits on the audit's disk.
        self.close(&device_id, open.generation, &open.pending).await;
    }

    /// Forward `mcp` and the grant that authorizes it, then wait for the device's own answer.
    ///
    /// The request waits up to [`RECONNECT_WAIT`] for a live channel. Once it is written, it is bound
    /// to the channel that carried it: a replacement does not inherit the pending request, which
    /// therefore fails as [`RequestError::Disconnected`] and is not retried by the console.
    pub(crate) async fn request(
        &self,
        device_id: &str,
        mcp: Value,
        auth: &RequestAuth<'_>,
        trace: &str,
    ) -> Result<Reply, RequestError> {
        self.request_within_acknowledged(device_id, mcp, auth, trace, self.reply_timeout)
            .await
            .map(|answered| answered.reply)
    }

    /// Forward an exchange and keep the machine position the answer names.
    ///
    /// The proxied path is the one caller that needs it: its audit line records the same call, and
    /// the position is what lets a reader fetch the machine's own row later.
    pub(crate) async fn request_acknowledged(
        &self,
        device_id: &str,
        mcp: Value,
        auth: &RequestAuth<'_>,
        trace: &str,
    ) -> Result<Answered, RequestError> {
        self.request_within_acknowledged(device_id, mcp, auth, trace, self.reply_timeout)
            .await
    }

    /// Forward `mcp` and wait `reply` for the device's answer.
    ///
    /// [`request`](Self::request) uses [`REPLY_TIMEOUT`], which is right for a tool that answers in
    /// milliseconds. `runs.exec` is the exception: it blocks on the device for the command's own
    /// timeout, so the proxy passes the run's wait here — otherwise the console would answer 504 while
    /// the command kept running and its history row was still written.
    /// Forward an exchange, wait `reply` for an answer, and keep the machine's position for it.
    pub(crate) async fn request_within_acknowledged(
        &self,
        device_id: &str,
        mcp: Value,
        auth: &RequestAuth<'_>,
        trace: &str,
        reply: Duration,
    ) -> Result<Answered, RequestError> {
        let _in_flight = InFlight::begin(self, device_id)?;
        let id = self.next_request.fetch_add(1, Ordering::Relaxed);
        let (outbound, pending, receiver) = self
            .wait_for_channel(device_id, id)
            .await
            .ok_or(RequestError::Offline)?;

        let _guard = PendingGuard {
            pending: pending.clone(),
            id,
        };

        let (accepted, accepted_rx) = oneshot::channel();
        let mut frame = summrise_protocol::Frame::call(id, mcp);
        frame.trace = Some(trace.to_owned());
        auth.attach(&mut frame);
        let frame = serde_json::to_string(&frame).expect("the frame serializes");
        let queued = outbound.max_capacity().saturating_sub(outbound.capacity());
        match outbound.try_send(Outbound::Text {
            id,
            frame,
            accepted,
        }) {
            Ok(()) => {
                self.peak_queued.fetch_max(queued + 1, Ordering::Relaxed);
            }
            Err(TrySendError::Full(_)) => {
                self.peak_queued.fetch_max(queued, Ordering::Relaxed);
                return Err(RequestError::Busy);
            }
            Err(TrySendError::Closed(_)) => return Err(RequestError::Offline),
        }

        match tokio::time::timeout(self.send_timeout, accepted_rx).await {
            // No frame was accepted inside the bound; the serve loop closes the channel itself.
            Err(_) => return Err(RequestError::SendTimeout),
            Ok(Ok(Ok(()))) => {}
            Ok(Ok(Err(error))) => return Err(error),
            // The serving task ended before it could accept the frame.
            Ok(Err(_)) => return Err(RequestError::Disconnected),
        }

        // The answer has its own bound: a device that accepted the frame and then stopped working
        // must not hold the operator's request open forever.
        match tokio::time::timeout(reply, receiver).await {
            Err(_) => Err(RequestError::ReplyTimeout),
            Ok(Ok(answer)) => answer,
            // The sender was dropped: the channel closed without answering.
            Ok(Err(_)) => Err(RequestError::Disconnected),
        }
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

    /// Open a terminal subscription on a device's channel for `workspace`.
    ///
    /// The frame carries a `terminal.read` as its request: that is what the device authorizes, what
    /// it executes once (the ack is the first read), and what its audit records. What follows is
    /// pushed — `{"term": {...}}` frames with no request id — until the caller drops the receiver
    /// and [`ChannelRegistry::unsubscribe`] stops it.
    ///
    /// The owner check is the first thing this method does, **before** a request id is taken, a
    /// sink is inserted, or a frame is queued: a workspace that does not own the device gets only
    /// the denial code, no frame bytes on the socket and no state left behind. No owner id enters
    /// the error, the frame, or a log.
    // The arity is `subscribe`'s existing six arguments plus the caller's workspace; bundling
    // them would churn every current caller and Task 8's wire-up for no behavior change.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn subscribe_for(
        &self,
        device_id: &str,
        session_id: &str,
        from: u64,
        mcp: Value,
        auth: &RequestAuth<'_>,
        trace: &str,
        workspace: &WorkspaceId,
    ) -> Result<(u64, mpsc::Receiver<Value>, Reply), StreamDenied> {
        {
            let mut owners = lock(&self.owners);
            if let Some(owner) = owners.get(device_id) {
                if *owner != *workspace {
                    return Err(StreamDenied::WorkspaceDenied(WS_STREAM_DENIED));
                }
            } else {
                // A channel with no recorded owner is the legacy in-memory case: adopt it into the
                // caller's workspace once, the same rule a persisted registry applies at load.
                owners.insert(device_id.to_owned(), *workspace);
            }
        }
        let _in_flight = InFlight::begin(self, device_id).map_err(StreamDenied::Request)?;
        let id = self.next_request.fetch_add(1, Ordering::Relaxed);
        let (outbound, pending, receiver) = self
            .wait_for_channel(device_id, id)
            .await
            .ok_or(StreamDenied::Request(RequestError::Offline))?;
        // The sink exists before the frame is sent: a device may push before the ack is read.
        let (sink, stream) = mpsc::channel::<Value>(CHANNEL_CAPACITY);
        lock(&self.streams).insert(id, sink);
        let guard = StreamSubscription {
            streams: &self.streams,
            id,
            armed: true,
        };
        let _pending = PendingGuard {
            pending: pending.clone(),
            id,
        };
        let (accepted, accepted_rx) = oneshot::channel();
        let mut frame = summrise_protocol::Frame::follow(id, mcp, session_id.to_owned(), from);
        frame.trace = Some(trace.to_owned());
        auth.attach(&mut frame);
        let frame = serde_json::to_string(&frame).expect("the frame serializes");
        match outbound.try_send(Outbound::Text {
            id,
            frame,
            accepted,
        }) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => return Err(StreamDenied::Request(RequestError::Busy)),
            Err(TrySendError::Closed(_)) => {
                return Err(StreamDenied::Request(RequestError::Offline))
            }
        }
        match tokio::time::timeout(self.send_timeout, accepted_rx).await {
            Err(_) => return Err(StreamDenied::Request(RequestError::SendTimeout)),
            Ok(Ok(Ok(()))) => {}
            Ok(Ok(Err(error))) => return Err(StreamDenied::Request(error)),
            Ok(Err(_)) => return Err(StreamDenied::Request(RequestError::Disconnected)),
        }
        match tokio::time::timeout(self.reply_timeout, receiver).await {
            Err(_) => Err(StreamDenied::Request(RequestError::ReplyTimeout)),
            Ok(Ok(answer)) => answer
                .map(|answered| {
                    guard.disarm();
                    (id, stream, answered.reply)
                })
                .map_err(StreamDenied::Request),
            Ok(Err(_)) => Err(StreamDenied::Request(RequestError::Disconnected)),
        }
    }

    /// Stop a terminal subscription: drop its sink and tell the device to stop following.
    ///
    /// It is deliberately not awaited: a closed tab must not wait on a device, and the frames that
    /// race the unsubscribe find no sink and are dropped.
    pub(crate) fn unsubscribe(&self, device_id: &str, sub: u64) {
        lock(&self.streams).remove(&sub);
        let outbound = lock(&self.live)
            .get(device_id)
            .map(|live| live.outbound.clone());
        let Some(outbound) = outbound else {
            return;
        };
        let id = self.next_request.fetch_add(1, Ordering::Relaxed);
        let frame = serde_json::to_string(&summrise_protocol::Frame::unsubscribe(id, sub))
            .expect("the frame serializes");
        let (accepted, _dropped) = oneshot::channel();
        let _ = outbound.try_send(Outbound::Text {
            id,
            frame,
            accepted,
        });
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
        {
            let mut delivery = lock(&self.control);
            delivery.pending.remove(device_id);
            delivery.applied.remove(device_id);
        }
    }

    /// Wait for a live channel and claim a waiter slot on it, or `None` when the bound expires.
    ///
    /// The sender is inserted while the live map is held, so a channel cannot be replaced between
    /// "found" and "waiting on it": either the request is registered before the replacement clears
    /// the pending set, or it finds the replacement.
    async fn wait_for_channel(
        &self,
        device_id: &str,
        id: u64,
    ) -> Option<(mpsc::Sender<Outbound>, Pending, oneshot::Receiver<Answer>)> {
        let deadline = tokio::time::Instant::now() + RECONNECT_WAIT;

        loop {
            // Interest is registered before the map is read: a channel that opens between the read
            // and the await must still wake this waiter. `notify_waiters` does not store a permit.
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            {
                let live = lock(&self.live);
                if let Some(channel) = live.get(device_id) {
                    let (sender, receiver) = oneshot::channel();
                    lock(&channel.pending).insert(id, sender);
                    return Some((channel.outbound.clone(), channel.pending.clone(), receiver));
                }
            }

            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return None;
            }
            if tokio::time::timeout(remaining, notified).await.is_err() {
                return None;
            }
        }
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
            {
                let mut delivery = lock(&self.control);
                delivery.pending.remove(device_id);
                delivery.applied.remove(device_id);
            }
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

/// The two sections an unsolicited status frame may carry: the machine facts and the device's own
/// update story. Either may be absent; a frame with neither is simply not stored.
struct Unsolicited {
    /// Whether this is the device's host status report (as opposed to a pushed journal event).
    status: bool,
    host: Option<serde_json::Value>,
    update: Option<serde_json::Value>,
    /// The device's measured channel gap on the first frame after a loss, when it sent one.
    gap_ms: Option<u64>,
    /// A pushed event from the device's own journal, relayed to the page's stream.
    events: Option<serde_json::Value>,
    /// The range retention took from a subscription, which is not an event: it carries no journal
    /// sequence and is published as its own notice.
    reset: Option<serde_json::Value>,
    /// The services the device registered in this frame, already validated and version-checked.
    services: Option<Vec<ServiceName>>,
    /// The control-state version a device advertised in its status frame.
    control_state: Option<u32>,
    /// The epoch pin the device reported applying, when it reported one.
    epoch: Option<u64>,
    /// The revocation version a device advertised in its status frame.
    revocation_state: Option<u32>,
    /// The revocation epoch the device reported applying, when it reported one.
    revocation_epoch: Option<u64>,
}

/// Hand one inbound text frame to whoever is waiting for it.
///
/// Two kinds arrive on this socket: answers to the console's requests (keyed by envelope id), and the
/// device's own status reports, which have no id and are what the console shows without asking. A
/// status frame comes back to the caller to store; an answer is delivered to its waiter.
/// The `target` query parameter a stream request named, if any: the hub key the upstream
/// receive arm asks. The value is registered exactly as sent; the N3 registry owns its meaning.
fn query_target(body: &Value) -> Option<String> {
    body.get("query")
        .and_then(Value::as_str)?
        .split('&')
        .find_map(|pair| {
            let (name, value) = pair.split_once('=')?;
            (name == "target" && !value.is_empty()).then(|| value.to_owned())
        })
}

fn deliver(
    pending: &Mutex<HashMap<u64, oneshot::Sender<Answer>>>,
    streams: &Mutex<HashMap<u64, mpsc::Sender<Value>>>,
    text: &str,
) -> Option<Unsolicited> {
    let value: serde_json::Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(error) => {
            eprintln!("summrise-console: device sent a malformed frame: {error}");
            return None;
        }
    };
    // A pushed terminal frame is neither an answer nor a host report: it belongs to the
    // subscription it names, and a subscriber that is gone drops it (the sender is removed, so the
    // next frame is not even tried).
    if let Some(term) = value.get("term") {
        if let Some(sub) = term.get("sub").and_then(Value::as_u64) {
            let mut sinks = lock(streams);
            match sinks.get(&sub) {
                Some(sink) if sink.try_send(term.clone()).is_ok() => {}
                Some(_) => {
                    sinks.remove(&sub);
                }
                None => {}
            }
        }
        return None;
    }
    if let Some(event) = value.get("evt") {
        if let Some(reset) = event.get("reset") {
            return Some(Unsolicited {
                status: false,
                host: None,
                update: None,
                gap_ms: None,
                events: None,
                reset: Some(reset.clone()),
                services: None,
                control_state: None,
                epoch: None,
                revocation_state: None,
                revocation_epoch: None,
            });
        }
        return Some(Unsolicited {
            status: false,
            host: None,
            update: None,
            gap_ms: None,
            events: Some(event.clone()),
            reset: None,
            services: None,
            control_state: None,
            epoch: None,
            revocation_state: None,
            revocation_epoch: None,
        });
    }
    if value.get("id").is_none() {
        return Some(Unsolicited {
            status: true,
            host: value.get("host").cloned(),
            update: value.get("update").cloned(),
            gap_ms: parse_channel_gap_ms(value.get("channel_gap_ms")),
            events: None,
            reset: None,
            services: value.get("services").and_then(parse_services),
            control_state: value
                .get("features")
                .and_then(|features| features.get("control_state"))
                .and_then(Value::as_u64)
                .and_then(|version| u32::try_from(version).ok()),
            epoch: value.get("epoch").and_then(Value::as_u64),
            revocation_state: value
                .get("features")
                .and_then(|features| features.get("revocations"))
                .and_then(Value::as_u64)
                .and_then(|version| u32::try_from(version).ok()),
            revocation_epoch: value.get("revocation_epoch").and_then(Value::as_u64),
        });
    }
    let frame: summrise_protocol::Answer = match serde_json::from_value(value) {
        Ok(frame) => frame,
        Err(error) => {
            eprintln!("summrise-console: device sent a malformed frame: {error}");
            return None;
        }
    };

    let reply = match frame.body {
        summrise_protocol::Body::Result { result } => Reply::Result(result),
        summrise_protocol::Body::Error { error } => Reply::Error(error),
    };

    match lock(pending).remove(&frame.id) {
        Some(sender) => {
            let _ = sender.send(Ok(Answered {
                reply,
                journal_seq: frame.journal_seq,
            }));
        }
        None => {
            eprintln!(
                "summrise-console: device answered unknown request id {}",
                frame.id
            );
        }
    }
    None
}

/// The services a status frame registers, or `None` when it carries none this console can read.
///
/// A registration is read whole or not at all: a malformed name, a list over the wire bound or a
/// version this build does not know is logged and refused, never half-registered. An older device
/// that sends no section is the ordinary `None`, not a failure.
fn parse_services(raw: &Value) -> Option<Vec<ServiceName>> {
    let registration: ServiceRegistration = match serde_json::from_value(raw.clone()) {
        Ok(registration) => registration,
        Err(error) => {
            eprintln!("summrise-console: device sent a malformed service registration: {error}");
            return None;
        }
    };
    if !registration.understood() {
        eprintln!(
            "summrise-console: device sent service registration version {}; this console reads {}",
            registration.v,
            summrise_protocol::SERVICE_REGISTRATION_VERSION
        );
        return None;
    }
    Some(registration.names)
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
mod tests {
    use super::*;
    use crate::grants::Grant;

    fn grant() -> GrantEnvelope {
        GrantEnvelope {
            grant: Grant {
                device_id: "ab".repeat(32),
                tools: vec!["files.read".to_owned()],
                expires_at_ms: u64::MAX,
                allow_destructive: false,
                nonce: String::new(),
                grant_epoch: 0,
            },
            signature: "00".repeat(64),
        }
    }

    fn device_id() -> String {
        "ab".repeat(32)
    }

    /// A deterministic workspace; `fixture` never mints a real identity.
    fn ws(index: u8) -> WorkspaceId {
        crate::workspace::Workspace::fixture(index).id
    }

    /// A registry whose clock the test moves by hand, so presence is a number rather than a sleep.
    fn registry_with_clock(start_ms: u64) -> (ChannelRegistry, Arc<AtomicU64>) {
        ChannelRegistry::test_with_clock(start_ms)
    }

    /// The unit-level truth the fleet row reads: a socket alone is not an observation.
    #[tokio::test]
    async fn a_socket_alone_is_not_presence() {
        let (registry, _clock) = registry_with_clock(1_000_000);
        let id = device_id();
        let _open = registry.open(&id).await;

        assert!(
            !registry.online_for(&registry.local, &id),
            "an open channel is not a frame"
        );
        assert_eq!(
            registry.last_frame(&id),
            None,
            "the console has seen nothing, so it has no moment to serve"
        );
    }

    /// A frame ten seconds ago is inside the window, and the moment it arrived is what `/fleet`
    /// would serve.
    #[tokio::test]
    async fn a_frame_ten_seconds_ago_is_online() {
        let (registry, clock) = registry_with_clock(1_000_000);
        let id = device_id();
        let open = registry.open(&id).await;
        registry.record_frame(&id, open.generation);

        clock.fetch_add(10_000, Ordering::Relaxed);
        assert!(
            registry.online_for(&registry.local, &id),
            "10 s is inside the {PRESENCE_WINDOW:?} window"
        );
        assert_eq!(registry.last_frame(&id), Some(1_000_000));
    }

    /// Past the window the channel is offline, and the moment is left where it was rather than
    /// moved to now: the console saw the frame then, not later.
    #[tokio::test]
    async fn a_channel_silent_for_two_hundred_seconds_is_offline_with_the_same_moment() {
        let (registry, clock) = registry_with_clock(1_000_000);
        let id = device_id();
        let open = registry.open(&id).await;
        registry.record_frame(&id, open.generation);

        clock.fetch_add(200_000, Ordering::Relaxed);
        assert!(
            !registry.online_for(&registry.local, &id),
            "200 s is past the window"
        );
        assert_eq!(
            registry.last_frame(&id),
            Some(1_000_000),
            "the last moment is unchanged"
        );
    }

    /// A replacement starts with an empty presence clock: the old socket's frame is not evidence
    /// that the new one is alive. The console's last-seen moment survives the close, because it
    /// happened.
    #[tokio::test]
    async fn a_reopened_channel_has_no_presence_until_a_frame() {
        let (registry, _clock) = registry_with_clock(1_000_000);
        let id = device_id();
        let first = registry.open(&id).await;
        registry.record_frame(&id, first.generation);
        assert!(registry.online_for(&registry.local, &id));

        let second = registry.open(&id).await;
        assert!(
            !registry.online_for(&registry.local, &id),
            "the new channel has received no frame yet"
        );
        assert_eq!(
            registry.last_frame(&id),
            Some(1_000_000),
            "the moment the console saw is a fact about the past"
        );
        // A frame from the replaced socket must not count for the replacement either.
        registry.record_frame(&id, first.generation);
        assert!(
            !registry.online_for(&registry.local, &id),
            "a stale generation is not presence"
        );

        registry.record_frame(&id, second.generation);
        assert!(
            registry.online_for(&registry.local, &id),
            "the new channel's own frame is"
        );
    }

    /// Presence is keyed by the channel's owner as well as its device id: a workspace that does
    /// not own the channel never reads it online, however recently its socket sent a frame.
    #[tokio::test]
    async fn a_foreign_workspace_never_reads_a_device_online() {
        let (registry, _clock) = registry_with_clock(1_000_000);
        let a = ws(1);
        let b = ws(2);
        let id = device_id();
        registry.admit_for(&id, &a);
        let open = registry.open(&id).await;
        registry.record_frame(&id, open.generation);

        assert!(registry.online_for(&a, &id), "the owner reads its channel");
        assert!(
            !registry.online_for(&b, &id),
            "another workspace is never online for this device"
        );
    }

    /// One device id under two workspaces: the answer follows the channel's current owner and
    /// never leaks the other workspace's row or presence.
    #[tokio::test]
    async fn the_same_device_id_in_two_workspaces_never_crosses() {
        let (registry, _clock) = registry_with_clock(1_000_000);
        let a = ws(1);
        let b = ws(2);
        let id = device_id();
        registry.admit_for(&id, &a);
        let open = registry.open(&id).await;
        registry.record_frame(&id, open.generation);
        registry.register_services(&id, open.generation, &names(&["terminal"]));
        assert_eq!(registry.services(&a, &id), names(&["terminal"]));
        assert!(!registry.online_for(&b, &id));
        assert!(registry.services(&b, &id).is_empty());

        // The same id reconnects under B: the channel is B's now and A reads nothing.
        registry.admit_for(&id, &b);
        let reopened = registry.open(&id).await;
        registry.record_frame(&id, reopened.generation);
        assert!(!registry.online_for(&a, &id), "A never reads B's channel");
        assert!(registry.online_for(&b, &id));
        assert!(registry.services(&a, &id).is_empty());
        assert!(registry
            .route_service(&a, &names(&["terminal"])[0])
            .is_empty());
    }

    /// A device id from another workspace answers exactly like one that does not exist: offline
    /// and no services, with no error and no different shape to probe.
    #[tokio::test]
    async fn an_unknown_device_and_a_foreign_device_answer_the_same() {
        let (registry, _clock) = registry_with_clock(1_000_000);
        let a = ws(1);
        let b = ws(2);
        let id = device_id();
        let unknown = "ff".repeat(32);
        registry.admit_for(&id, &b);
        let open = registry.open(&id).await;
        registry.record_frame(&id, open.generation);
        registry.register_services(&id, open.generation, &names(&["terminal"]));
        assert!(registry.online_for(&b, &id), "the device is real in B");

        assert_eq!(
            registry.online_for(&a, &id),
            registry.online_for(&a, &unknown),
            "a foreign id and an unknown id answer the same"
        );
        assert!(!registry.online_for(&a, &id));
        assert_eq!(
            registry.services(&a, &id),
            registry.services(&a, &unknown),
            "neither names a service"
        );
        assert!(registry
            .route_service(&a, &names(&["terminal"])[0])
            .is_empty());
    }

    /// The window is inclusive at its edge and exclusive one millisecond past it.
    #[tokio::test]
    async fn presence_expires_exactly_at_the_window() {
        let (registry, clock) = registry_with_clock(1_000_000);
        let a = ws(1);
        let id = device_id();
        registry.admit_for(&id, &a);
        let open = registry.open(&id).await;
        registry.record_frame(&id, open.generation);

        clock.fetch_add(PRESENCE_WINDOW.as_millis() as u64, Ordering::Relaxed);
        assert!(
            registry.online_for(&a, &id),
            "exactly at the window is still inside it"
        );
        clock.fetch_add(1, Ordering::Relaxed);
        assert!(
            !registry.online_for(&a, &id),
            "one millisecond past the window is offline"
        );
    }

    /// The window is derived from the device's report cadence rather than chosen independently.
    #[test]
    fn the_presence_window_is_two_and_a_half_host_reports() {
        assert_eq!(PRESENCE_WINDOW, DEVICE_REPORT_INTERVAL * 5 / 2);
        assert_eq!(PRESENCE_WINDOW, Duration::from_secs(150));
    }

    /// What the operator's device list reads: a channel that is open now, and what the device said
    /// about itself on the way in.
    #[tokio::test]
    async fn the_registry_reports_online_and_what_the_device_announced() {
        let registry = ChannelRegistry::new();
        assert!(
            !registry.online_for(&registry.local, &device_id()),
            "no channel yet"
        );
        assert_eq!(registry.version(&device_id()), None);
        assert_eq!(registry.name(&device_id()), None);

        registry.announce_version(&device_id(), "0.3.11");
        registry.announce_name(&device_id(), "desktop-9vh92bj");
        assert_eq!(registry.version(&device_id()).as_deref(), Some("0.3.11"));
        assert_eq!(
            registry.name(&device_id()).as_deref(),
            Some("desktop-9vh92bj")
        );

        let open = registry.open(&device_id()).await;
        assert!(
            !registry.online_for(&registry.local, &device_id()),
            "a channel that has sent no frame is not presence"
        );
        registry.record_frame(&device_id(), open.generation);
        assert!(
            registry.online_for(&registry.local, &device_id()),
            "the frame is what makes it online"
        );
    }

    #[test]
    fn a_status_frame_is_not_an_answer_and_is_handed_back() {
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let streams: Mutex<HashMap<u64, mpsc::Sender<Value>>> = Mutex::new(HashMap::new());
        let stored = deliver(
            &pending,
            &streams,
            r#"{"host":{"machine":"desktop-9vh92bj","sessions":[{"id":2,"state":"disconnected"}]}}"#,
        )
        .expect("a status frame comes back for storage");
        assert_eq!(
            stored.host.as_ref().map(|host| &host["machine"]),
            Some(&serde_json::json!("desktop-9vh92bj"))
        );
        assert!(
            stored.update.is_none(),
            "this frame carried no update story"
        );
        assert!(
            pending.lock().expect("the pending set").is_empty(),
            "a status frame must not be mistaken for an answer"
        );
    }

    /// A pushed journal event is carried back to the stream, never mistaken for an answer.
    #[test]
    fn a_pushed_event_comes_back_for_the_stream() {
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let streams: Mutex<HashMap<u64, mpsc::Sender<Value>>> = Mutex::new(HashMap::new());
        let frame = deliver(
            &pending,
            &streams,
            r#"{"evt":{"sub":3,"event":{"v":1,"seq":5,"type":"session.opened"}}}"#,
        )
        .expect("a pushed event comes back for the stream");
        let event = frame.events.expect("the event section is carried");
        assert_eq!(event["sub"], 3);
        assert_eq!(event["event"]["seq"], 5);
    }

    /// A reset names what retention took; it has no journal sequence, so it must not be handed to
    /// the page as an event with a made-up one.
    #[test]
    fn a_reset_frame_comes_back_apart_from_an_event() {
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let streams: Mutex<HashMap<u64, mpsc::Sender<Value>>> = Mutex::new(HashMap::new());
        let frame = deliver(
            &pending,
            &streams,
            r#"{"evt":{"sub":3,"reset":{"snapshot_seq":4,"lost":{"from":1,"to":4}}}}"#,
        )
        .expect("a reset comes back for the stream");
        assert!(frame.events.is_none(), "a reset is not a journal event");
        let reset = frame.reset.expect("the reset section is carried");
        assert_eq!(reset["snapshot_seq"], 4);
        assert_eq!(reset["lost"]["from"], 1);
        assert_eq!(reset["lost"]["to"], 4);
    }

    /// The event cursor outlives a channel: a first connect is live-only, and every later one asks
    /// for the row after the last sequence this console saw.
    #[test]
    fn the_event_cursor_resumes_after_the_last_sequence_seen() {
        let registry = ChannelRegistry::new();
        let id = device_id();
        assert_eq!(
            registry.events_from(&id),
            u64::MAX,
            "a first connect is live-only"
        );
        registry.record_event_seq(&id, 5);
        assert_eq!(registry.events_from(&id), 6);
        registry.record_event_seq(&id, 4);
        assert_eq!(
            registry.events_from(&id),
            6,
            "the cursor never moves backwards"
        );
    }

    /// **THE MACHINE'S POSITION RIDES THE FRAME, NOT THE BODY (round 9).** A device answer may name
    /// the outcome half's journal `seq` beside its JSON-RPC body; the waiter receives it, and an
    /// answer that names none is the shape every older device sends.
    #[test]
    fn an_answer_carries_the_machines_sequence_beside_its_body() {
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let streams: Mutex<HashMap<u64, mpsc::Sender<Value>>> = Mutex::new(HashMap::new());
        let (sender, receiver) = oneshot::channel();
        lock(&pending).insert(7, sender);

        assert!(deliver(
            &pending,
            &streams,
            r#"{"id":7,"result":{"jsonrpc":"2.0","id":7,"result":{}},"journal_seq":814}"#,
        )
        .is_none());
        let answered = receiver
            .blocking_recv()
            .expect("the waiter gets an answer")
            .expect("the exchange answered");
        assert_eq!(answered.journal_seq, Some(814));
        assert_eq!(
            answered.reply,
            Reply::Result(serde_json::json!({ "jsonrpc": "2.0", "id": 7, "result": {} }))
        );

        let (sender, receiver) = oneshot::channel();
        lock(&pending).insert(8, sender);
        assert!(deliver(
            &pending,
            &streams,
            r#"{"id":8,"result":{"jsonrpc":"2.0","id":8,"result":{}}}"#,
        )
        .is_none());
        let answered = receiver
            .blocking_recv()
            .expect("the waiter gets an answer")
            .expect("the exchange answered");
        assert_eq!(
            answered.journal_seq, None,
            "an older device names no position"
        );
    }

    /// The update section has its own slot on the stored frame. It is not folded into the host facts
    /// and it is not composed here: a device that sends both keeps them apart on the way through.
    #[test]
    fn a_status_frames_update_section_comes_back_beside_its_host_facts() {
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let streams: Mutex<HashMap<u64, mpsc::Sender<Value>>> = Mutex::new(HashMap::new());
        let stored = deliver(
            &pending,
            &streams,
            concat!(
                r#"{"host":{"machine":"workshop"},"#,
                r#""update":{"current":"0.3.275","verdict":{"outcome":"ok","detail":"started 0.3.275"}}}"#,
            ),
        )
        .expect("a status frame comes back for storage");
        assert_eq!(
            stored.host.as_ref().map(|host| &host["machine"]),
            Some(&serde_json::json!("workshop"))
        );
        assert_eq!(
            stored.update.as_ref().map(|update| &update["current"]),
            Some(&serde_json::json!("0.3.275"))
        );
    }

    #[test]
    fn an_answer_with_no_waiter_is_dropped_without_panicking() {
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let streams: Mutex<HashMap<u64, mpsc::Sender<Value>>> = Mutex::new(HashMap::new());
        assert!(deliver(&pending, &streams, r#"{"id":7,"result":{}}"#).is_none());
    }

    /// The frame the console writes carries the call's `trace.call`, which is what the device puts
    /// on its journal pair and what the console's audit line names: the join is one value, sent.
    #[tokio::test]
    async fn a_request_carries_the_callers_trace_on_the_wire() {
        let registry =
            ChannelRegistry::with_timeouts(Duration::from_millis(500), Duration::from_millis(500));
        let open = registry.open(&device_id()).await;
        let mut commands = open.commands;
        let frame = tokio::spawn(async move {
            let Some(Outbound::Text {
                frame, accepted, ..
            }) = commands.recv().await
            else {
                panic!("the registry writes one frame");
            };
            let _ = accepted.send(Ok(()));
            frame
        });
        let _answer = tokio::spawn(async move {
            // The device answers, so the request returns instead of timing out.
            tokio::time::sleep(Duration::from_millis(300)).await;
        });

        tokio::spawn({
            let registry = Arc::new(registry);
            let registry_clone = Arc::clone(&registry);
            async move {
                let _ = registry_clone
                    .request(
                        &device_id(),
                        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call" }),
                        &RequestAuth::Grant(&grant()),
                        "console-abc-7",
                    )
                    .await;
            }
        });

        let written: Value = serde_json::from_str(&frame.await.expect("the frame is written"))
            .expect("the frame is JSON");
        assert_eq!(written["trace"], json!("console-abc-7"), "{written}");
        assert_eq!(written["mcp"]["method"], json!("tools/call"), "{written}");
    }

    /// A call this console proxied is already a row from its own audit; the device's half of the
    /// same call must not be relayed as a second row. A call the console never proxied — the
    /// panel's, a mesh peer's, a direct loopback client's — must be, or the page never sees it.
    #[test]
    fn the_relay_drops_a_call_this_console_minted_and_keeps_a_foreign_one() {
        let registry = ChannelRegistry::new();
        let own = registry.mint_trace();
        // The frame's shape: the subscription's envelope under `event`, as `deliver` stores it.
        let relayed = |kind: &str, trace: Value| {
            json!({ "seq": 4, "event": { "v": 1, "plane": "control", "seq": 4, "type": kind,
                                        "ts": "2026-11-13T00:00:00Z", "trace": trace,
                                        "payload": {} } })
        };
        assert!(
            !registry.relays_call(&relayed("call.finished", json!({ "call": own }))),
            "the console's own call is not relayed twice"
        );
        assert!(
            registry.relays_call(&relayed("call.finished", json!({ "call": "panel-3" }))),
            "a call from another door reaches the page"
        );
        assert!(
            registry.relays_call(&relayed("session.opened", Value::Null)),
            "an event that is not a call has no trace and is still relayed"
        );
        // A trace minted by an earlier console process is not this process's: the prefix is random.
        assert!(
            registry.relays_call(&relayed(
                "call.finished",
                json!({ "call": "console-00000000-1" })
            )),
            "only this process's traces are dropped"
        );
    }

    /// Drive the real request producer through socket acceptance, then revoke before any reply.
    async fn accept_then_revoke(registry: &ChannelRegistry, open: &mut OpenChannel) -> Value {
        let Some(Outbound::Text {
            id,
            frame,
            accepted,
        }) = open.commands.recv().await
        else {
            panic!("the real request must queue a frame before revocation");
        };
        let frame: Value = serde_json::from_str(&frame).expect("the queued frame is JSON");
        assert_eq!(frame["id"], json!(id));
        assert!(lock(&open.pending).contains_key(&id));
        accepted
            .send(Ok(()))
            .expect("the request is still waiting for socket acceptance");
        registry.disconnect(&device_id());
        assert!(matches!(
            open.commands.recv().await,
            Some(Outbound::Close("the operator revoked this device"))
        ));
        frame
    }

    #[tokio::test]
    async fn revoking_an_accepted_request_is_disconnected() {
        let registry =
            ChannelRegistry::with_timeouts(Duration::from_secs(2), Duration::from_secs(2));
        let device_id = device_id();
        let mut open = registry.open(&device_id).await;
        let grant = grant();
        let auth = RequestAuth::Grant(&grant);
        let request = registry.request_acknowledged(
            &device_id,
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "runs.exec", "arguments": { "command": "stub-only" } } }),
            &auth,
            "accepted-request-revoked",
        );
        let (result, frame) = tokio::join!(request, accept_then_revoke(&registry, &mut open));
        assert_eq!(frame["mcp"]["params"]["name"], json!("runs.exec"));
        assert_eq!(result.unwrap_err(), RequestError::Disconnected);
        assert!(lock(&open.pending).is_empty());
        assert!(lock(&registry.in_flight).is_empty());
    }

    #[tokio::test]
    async fn revoking_an_accepted_subscription_is_disconnected_and_cleans_its_sink() {
        let registry =
            ChannelRegistry::with_timeouts(Duration::from_secs(2), Duration::from_secs(2));
        let device_id = device_id();
        let mut open = registry.open(&device_id).await;
        let grant = grant();
        let auth = RequestAuth::Grant(&grant);
        let subscription = registry.subscribe(
            &device_id,
            "session-revoked",
            0,
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "terminal.read", "arguments": { "session": "session-revoked" } } }),
            &auth,
            "accepted-subscription-revoked",
        );
        let (result, frame) = tokio::join!(subscription, accept_then_revoke(&registry, &mut open));
        assert_eq!(frame["mcp"]["params"]["name"], json!("terminal.read"));
        assert_eq!(result.err().unwrap(), RequestError::Disconnected);
        assert!(lock(&registry.streams).is_empty());
        assert!(lock(&open.pending).is_empty());
        assert!(lock(&registry.in_flight).is_empty());
    }

    /// A fake device under workspace A, a principal from B: no store serves B, and no frame
    /// reaches the device on B's behalf. The same calls from A still work in the same test.
    #[tokio::test]
    async fn a_b_session_cannot_subscribe_to_as_stream_or_read_its_events() {
        use crate::audit::{Audit, AuditDenied};
        use crate::captures::Captures;
        use crate::workspace::{Workspace, WS_AUDIT_DENIED, WS_STREAM_DENIED};
        // A 1×1 PNG, the same evidence the captures module stores byte for byte.
        const ONE_PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

        let a = Workspace::fixture(1);
        let b = Workspace::fixture(2);
        let device = device_id();

        let registry =
            ChannelRegistry::with_timeouts(Duration::from_secs(2), Duration::from_secs(2));
        let mut open = registry.open(&device).await;
        registry.admit_for(&device, &a.id);

        let dir = std::env::temp_dir().join(format!("summrise-t6-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let audit = Audit::new(&dir, crate::audit::AUDIT_MAX_BYTES);
        audit.admit_for(&device, &a.id);
        audit.publish(json!({
            "device_event": { "device": device, "event": { "seq": 7 } }
        }));

        let captures = Captures::new();
        let shot = captures
            .remember_for(&device, ONE_PIXEL, &a.id)
            .expect("a real PNG is evidence");

        // B is refused by every store, with no content and no frame bytes.
        assert!(
            captures.get_for(&device, &shot, &b.id).is_none(),
            "B must get no capture bytes"
        );
        assert_eq!(
            audit.events_after_for(&device, 0, &b.id),
            Err(AuditDenied::WorkspaceDenied(WS_AUDIT_DENIED))
        );
        let grant = grant();
        let auth = RequestAuth::Grant(&grant);
        let denied = registry
            .subscribe_for(
                &device,
                "session-b",
                0,
                json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": { "name": "terminal.read", "arguments": { "session": "session-b" } } }),
                &auth,
                "b-stream-denied",
                &b.id,
            )
            .await;
        assert_eq!(
            denied.err(),
            Some(StreamDenied::WorkspaceDenied(WS_STREAM_DENIED))
        );
        assert!(
            open.commands.try_recv().is_err(),
            "a refused subscription must write no frame bytes"
        );
        assert!(lock(&registry.in_flight).is_empty());
        assert!(lock(&registry.streams).is_empty());

        // The same calls from A succeed, without reclassifying B's refusal.
        assert!(captures.get_for(&device, &shot, &a.id).is_some());
        assert_eq!(audit.events_after_for(&device, 0, &a.id).unwrap().len(), 1);
        let subscription = registry.subscribe_for(
            &device,
            "session-a",
            0,
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "terminal.read", "arguments": { "session": "session-a" } } }),
            &auth,
            "a-stream",
            &a.id,
        );
        let (result, frame) = tokio::join!(subscription, accept_then_revoke(&registry, &mut open));
        assert_eq!(frame["mcp"]["params"]["name"], json!("terminal.read"));
        // The revoke helper accepts the frame and then disconnects, exactly as it does for the
        // pre-existing subscribe test: A's frame reached the device, B's never did.
        assert_eq!(
            result.err(),
            Some(StreamDenied::Request(RequestError::Disconnected))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_socket_that_never_accepts_a_frame_is_a_send_timeout() {
        let registry = ChannelRegistry::with_send_timeout(Duration::from_millis(50));
        // A channel exists, but no serving task ever accepts the frame: the socket is wedged.
        let _open = registry.open(&device_id()).await;

        let result = registry
            .request(
                &device_id(),
                json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
                &RequestAuth::Grant(&grant()),
                "test-trace",
            )
            .await;

        assert_eq!(result, Err(RequestError::SendTimeout));
        assert_eq!(
            registry.peak_queued_frames(),
            1,
            "one frame waited for the wedged socket: the queue is bounded, not unbounded"
        );
    }

    /// The canary's wedged device: the frame is accepted, the answer never arrives, and the
    /// operator's request waited for ever. The bound turns that into a 504 that says the device may
    /// still be working on it (a blind retry could execute twice).
    #[tokio::test]
    async fn a_device_that_accepts_and_never_answers_is_a_reply_timeout() {
        let registry = Arc::new(ChannelRegistry::with_timeouts(
            Duration::from_millis(50),
            Duration::from_millis(50),
        ));
        let open = registry.open(&device_id()).await;
        let commands = open.commands;
        // A device that accepts every frame and answers none.
        let acceptor = tokio::spawn(async move {
            let mut commands = commands;
            while let Some(Outbound::Text { accepted, .. }) = commands.recv().await {
                let _ = accepted.send(Ok(()));
            }
        });

        let result = registry
            .request(
                &device_id(),
                json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
                &RequestAuth::Grant(&grant()),
                "test-trace",
            )
            .await;

        assert_eq!(result, Err(RequestError::ReplyTimeout));
        acceptor.abort();
    }

    /// A run's channel wait follows the run, not the general answer bound. Without this, a command
    /// that outlives [`REPLY_TIMEOUT`] would be answered 504 by the channel while the device was still
    /// running it — the exact case the Runs page's timeout field made visible.
    #[tokio::test]
    async fn a_run_waits_past_the_general_reply_bound() {
        // The general bound is 20 ms; this device answers after 120 ms.
        let registry = Arc::new(ChannelRegistry::with_timeouts(
            Duration::from_millis(50),
            Duration::from_millis(20),
        ));
        let open = registry.open(&device_id()).await;
        let mut commands = open.commands;
        let pending = open.pending.clone();
        let streams: Arc<Mutex<HashMap<u64, mpsc::Sender<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let device = tokio::spawn(async move {
            while let Some(Outbound::Text {
                accepted, frame, ..
            }) = commands.recv().await
            {
                let _ = accepted.send(Ok(()));
                let pending = pending.clone();
                let streams = Arc::clone(&streams);
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    let id = serde_json::from_str::<serde_json::Value>(&frame)
                        .ok()
                        .and_then(|value| value.get("id").cloned())
                        .unwrap_or(serde_json::Value::Null);
                    let answer =
                        format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{{"answered":true}}}}"#);
                    let _ = deliver(&pending, &streams, &answer);
                });
            }
        });

        // The general bound gives up first.
        let general = registry
            .request(
                &device_id(),
                json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
                &RequestAuth::Grant(&grant()),
                "test-trace",
            )
            .await;
        assert_eq!(general, Err(RequestError::ReplyTimeout));

        // A run's own wait lets the same device answer.
        let run = registry
            .request_within_acknowledged(
                &device_id(),
                json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call" }),
                &RequestAuth::Grant(&grant()),
                "test-trace",
                Duration::from_millis(500),
            )
            .await
            .map(|answered| answered.reply);
        assert!(
            matches!(run, Ok(Reply::Result(ref value)) if value["answered"] == json!(true)),
            "the run's wait reads the late answer: {run:?}"
        );
        device.abort();
    }

    #[tokio::test]
    async fn the_in_flight_cap_refuses_rather_than_grows() {
        let registry = Arc::new(ChannelRegistry::with_send_timeout(Duration::from_millis(
            100,
        )));
        let _open = registry.open(&device_id()).await;

        let mut calls = Vec::new();
        for _ in 0..MAX_IN_FLIGHT_PER_DEVICE {
            let registry = registry.clone();
            calls.push(tokio::spawn(async move {
                registry
                    .request(
                        &device_id(),
                        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
                        &RequestAuth::Grant(&grant()),
                        "test-trace",
                    )
                    .await
            }));
        }
        // Wait until every spawned request has claimed its slot; a fixed sleep would make the
        // assertion depend on the scheduler.
        for _ in 0..1_000 {
            let in_flight = *lock(&registry.in_flight).get(&device_id()).unwrap_or(&0);
            if in_flight == MAX_IN_FLIGHT_PER_DEVICE {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert_eq!(
            *lock(&registry.in_flight).get(&device_id()).unwrap_or(&0),
            MAX_IN_FLIGHT_PER_DEVICE,
            "all slots are held before the overflow is attempted"
        );

        let overflow = registry
            .request(
                &device_id(),
                json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
                &RequestAuth::Grant(&grant()),
                "test-trace",
            )
            .await;
        assert_eq!(
            overflow,
            Err(RequestError::Busy),
            "the request past the cap is refused, never queued"
        );

        for call in calls {
            call.abort();
        }
    }

    fn names(values: &[&str]) -> Vec<ServiceName> {
        values
            .iter()
            .map(|value| ServiceName::parse(value).expect("test name is valid"))
            .collect()
    }

    fn status(text: Value) -> Unsolicited {
        deliver(
            &Mutex::new(HashMap::new()),
            &Mutex::new(HashMap::new()),
            &text.to_string(),
        )
        .expect("an id-less frame is a status frame")
    }

    #[test]
    fn an_old_device_that_never_advertised_gets_no_control_frame() {
        let registry = ChannelRegistry::new();
        // A 2.0.47 status frame carries neither `features` nor `epoch`: the console reads the
        // absence as "old" and announces no control version for it.
        let old = status(json!({ "host": { "machine": "workshop", "caps": [] } }));
        assert!(old.status, "an id-less frame is the device's status report");
        assert_eq!(old.control_state, None, "no features member means old");
        assert_eq!(old.epoch, None, "an old device reports no epoch pin");
        assert!(
            !registry.supports_control("old"),
            "no status frame means no control frame"
        );
        assert!(
            !registry.send_control("old", "{}".to_owned()),
            "the gate refuses before touching a socket"
        );

        let advertised = status(json!({
            "host": { "machine": "workshop" },
            "features": { "control_state": 1 }
        }));
        assert_eq!(advertised.control_state, Some(1));
        registry.announce_control_state("new", advertised.control_state.expect("advertised"));
        assert!(registry.supports_control("new"));
    }

    /// A signed control frame as the console writes it, carrying only the epoch a test reads.
    fn control(epoch: u64) -> String {
        json!({ "id": 0, "control": { "grant_epoch": epoch } }).to_string()
    }

    fn epoch_of(frame: &Value) -> u64 {
        frame["control"]["grant_epoch"]
            .as_u64()
            .expect("the epoch rides the frame")
    }

    /// A live device that advertised control state, owned by this store's namespace, with an
    /// injected clock. Returns the console side of its channel and the clock.
    async fn controlled_device(
        start_ms: u64,
    ) -> (ChannelRegistry, TestChannel, String, Arc<AtomicU64>) {
        let (registry, clock) = registry_with_clock(start_ms);
        let id = device_id();
        registry.admit_for(&id, &registry.local);
        let open = registry.open_for_test(&id).await;
        registry.record_frame(&id, open.generation);
        registry.announce_control_state(&id, 1);
        (registry, open, id, clock)
    }

    /// Fill a device's outbound queue so the next control write is refused, as a wedged socket's
    /// would be. The frames are real control frames; the test drains them when it needs room.
    fn fill_queue(registry: &ChannelRegistry, device_id: &str) {
        for _ in 0..CHANNEL_CAPACITY {
            assert!(
                registry.send_control(device_id, control(1)),
                "the queue has room until it is full"
            );
        }
        assert!(
            !registry.send_control(device_id, control(1)),
            "one past the capacity is refused"
        );
    }

    /// A bump whose write is lost to a full queue is kept, not dropped: the retry writes it.
    #[tokio::test]
    async fn a_full_queue_does_not_lose_the_epoch() {
        let (registry, mut open, id, clock) = controlled_device(1_000_000).await;
        fill_queue(&registry, &id);

        registry.broadcast_epoch(&registry.local, 5, control(5));
        assert_eq!(
            registry.control_pending(),
            1,
            "the fact is owed, not silently dropped"
        );

        // Drain the backlog; the retry then writes the owed fact.
        for _ in 0..CHANNEL_CAPACITY {
            assert_eq!(epoch_of(&open.next_control_frame().await), 1);
        }
        clock.fetch_add(CONTROL_RETRY_INTERVAL.as_millis() as u64, Ordering::Relaxed);
        assert_eq!(
            registry.retry_pending_control(clock.load(Ordering::Relaxed)),
            1
        );
        assert_eq!(epoch_of(&open.next_control_frame().await), 5);
    }

    /// The device's status epoch is the acknowledgement: it clears exactly the fact it satisfies.
    #[tokio::test]
    async fn a_device_that_reports_its_epoch_clears_the_pending_fact() {
        let (registry, mut open, id, _clock) = controlled_device(1_000_000).await;

        registry.broadcast_epoch(&registry.local, 6, control(6));
        assert_eq!(epoch_of(&open.next_control_frame().await), 6);
        assert_eq!(registry.control_pending(), 1, "no acknowledgement yet");

        registry.record_applied_epoch(&id, 6);
        assert_eq!(registry.control_pending(), 0);
        assert_eq!(registry.applied_epoch(&id), Some(6));
    }

    /// A device that advertised but did not apply is written again one interval later, not before.
    #[tokio::test]
    async fn a_device_behind_is_resent_within_the_retry_interval() {
        let (registry, mut open, _id, clock) = controlled_device(1_000_000).await;

        registry.broadcast_epoch(&registry.local, 8, control(8));
        assert_eq!(epoch_of(&open.next_control_frame().await), 8);

        clock.fetch_add(9_999, Ordering::Relaxed);
        assert_eq!(
            registry.retry_pending_control(clock.load(Ordering::Relaxed)),
            0
        );
        assert!(
            open.try_control_frame().is_none(),
            "less than one interval is not a retry"
        );

        clock.fetch_add(1, Ordering::Relaxed);
        assert_eq!(
            registry.retry_pending_control(clock.load(Ordering::Relaxed)),
            1
        );
        assert_eq!(epoch_of(&open.next_control_frame().await), 8);
    }

    /// The < 60 s gate, deterministically: bump at T, first write lost, retry at T+10 s applies.
    #[tokio::test]
    async fn a_bump_reaches_a_connected_device_within_the_gate() {
        let (registry, mut open, id, clock) = controlled_device(1_000_000).await;
        fill_queue(&registry, &id);

        let bump_at = clock.load(Ordering::Relaxed);
        registry.broadcast_epoch(&registry.local, 9, control(9));
        assert_eq!(registry.control_pending(), 1, "the first write is lost");

        for _ in 0..CHANNEL_CAPACITY {
            assert_eq!(epoch_of(&open.next_control_frame().await), 1);
        }
        clock.fetch_add(CONTROL_RETRY_INTERVAL.as_millis() as u64, Ordering::Relaxed);
        assert_eq!(
            registry.retry_pending_control(clock.load(Ordering::Relaxed)),
            1
        );
        assert_eq!(epoch_of(&open.next_control_frame().await), 9);
        registry.record_applied_epoch(&id, 9);

        let applied_at = clock.load(Ordering::Relaxed);
        assert!(
            applied_at - bump_at <= CONTROL_GATE.as_millis() as u64,
            "applied at +{} ms, the gate is {CONTROL_GATE:?}",
            applied_at - bump_at
        );
    }

    /// A fact nobody acknowledges does not vanish: after the gate it is counted stuck.
    #[tokio::test]
    async fn a_device_that_never_acks_is_visible_as_stuck_after_the_gate() {
        let (registry, _open, _id, clock) = controlled_device(1_000_000).await;

        let bump_at = clock.load(Ordering::Relaxed);
        registry.broadcast_epoch(&registry.local, 4, control(4));

        assert_eq!(
            registry.control_stuck(bump_at + CONTROL_GATE.as_millis() as u64 - 1),
            0,
            "inside the gate is behind, not stuck"
        );
        assert_eq!(
            registry.control_stuck(bump_at + CONTROL_GATE.as_millis() as u64),
            1
        );
        assert_eq!(
            registry.control_pending(),
            1,
            "stuck is visible, never silently dropped"
        );
    }

    /// An old device must never see the unknown frame, however often the fact is offered.
    #[tokio::test]
    async fn an_old_device_without_the_feature_gets_no_control_frame() {
        let (registry, mut open, _id, clock) = {
            let (registry, clock) = registry_with_clock(1_000_000);
            let id = device_id();
            registry.admit_for(&id, &registry.local);
            let open = registry.open_for_test(&id).await;
            registry.record_frame(&id, open.generation);
            (registry, open, id, clock)
        };

        registry.broadcast_epoch(&registry.local, 3, control(3));
        clock.fetch_add(CONTROL_RETRY_INTERVAL.as_millis() as u64, Ordering::Relaxed);
        assert_eq!(
            registry.retry_pending_control(clock.load(Ordering::Relaxed)),
            0
        );
        assert!(
            open.try_control_frame().is_none(),
            "an old device gets no control frame"
        );
    }

    /// A control frame is not a call: writing, retrying and acknowledging one writes no audit row.
    #[tokio::test]
    async fn a_control_frame_is_not_a_call() {
        use crate::audit::Audit;

        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("summrise-c4-4-{unique}"));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let reader = clock.clone();
        let audit = Audit::new(&dir, crate::audit::AUDIT_MAX_BYTES);
        let registry = ChannelRegistry::recording(
            audit.clone(),
            Arc::new(move || reader.load(Ordering::Relaxed)),
        );

        let id = device_id();
        registry.admit_for(&id, &registry.local);
        let mut open = registry.open_for_test(&id).await;
        let rows_after_join = audit.newest(10).await.len();
        assert_eq!(rows_after_join, 1, "the join is the only row so far");

        registry.record_frame(&id, open.generation);
        registry.announce_control_state(&id, 1);
        registry.broadcast_epoch(&registry.local, 2, control(2));
        assert_eq!(epoch_of(&open.next_control_frame().await), 2);
        registry.record_applied_epoch(&id, 2);
        clock.fetch_add(10_000, Ordering::Relaxed);
        registry.retry_pending_control(clock.load(Ordering::Relaxed));

        assert_eq!(
            audit.newest(10).await.len(),
            rows_after_join,
            "a control frame is not a call"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_status_frame_carries_a_service_registration() {
        let frame = status(json!({
            "host": { "machine": "workshop" },
            "services": { "v": 1, "names": ["browser", "files"] },
        }));

        assert!(frame.host.is_some(), "the host section is unchanged");
        assert_eq!(frame.services, Some(names(&["browser", "files"])));
    }

    /// An older device sends no section: that is the ordinary absent member, not a failure.
    #[test]
    fn a_frame_without_services_is_an_older_device_not_an_error() {
        let frame = status(json!({ "host": { "machine": "workshop" } }));

        assert!(frame.host.is_some());
        assert_eq!(frame.services, None);
    }

    /// The member is additive: a reader that only knows the old sections reads exactly what it
    /// read before, so an old console is not disturbed by a new device.
    #[test]
    fn an_old_reader_sees_the_old_sections_unchanged() {
        let without = status(json!({ "host": { "machine": "workshop" }, "channel_gap_ms": 41 }));
        let with = status(json!({
            "host": { "machine": "workshop" },
            "channel_gap_ms": 41,
            "services": { "v": 1, "names": ["terminal"] },
        }));

        assert_eq!(with.host, without.host);
        assert_eq!(with.gap_ms, without.gap_ms);
        assert!(with.services.is_some());
    }

    #[test]
    fn a_malformed_name_refuses_the_whole_registration() {
        let frame = status(json!({
            "host": { "machine": "workshop" },
            "services": { "v": 1, "names": ["browser", "Nope"] },
        }));

        assert_eq!(frame.services, None, "one bad name is not half-registered");
        assert!(frame.host.is_some(), "the rest of the frame still reads");
    }

    #[test]
    fn an_unknown_registration_version_is_ignored() {
        let frame = status(json!({ "services": { "v": 2, "names": ["terminal"] } }));

        assert_eq!(frame.services, None);
    }

    #[tokio::test]
    async fn a_channel_registers_services_and_loses_them_on_close() {
        let (registry, _clock) = registry_with_clock(1_000_000);
        let id = device_id();
        let open = registry.open(&id).await;
        registry.record_frame(&id, open.generation);

        registry.register_services(&id, open.generation, &names(&["browser", "files"]));
        assert_eq!(
            registry.services(&registry.local, &id),
            names(&["browser", "files"])
        );

        registry.close(&id, open.generation, &open.pending).await;
        assert!(
            registry.services(&registry.local, &id).is_empty(),
            "a closed channel serves nothing"
        );
    }

    #[tokio::test]
    async fn a_reconnect_replaces_the_previous_registration() {
        let (registry, _clock) = registry_with_clock(1_000_000);
        let id = device_id();
        let first = registry.open(&id).await;
        registry.record_frame(&id, first.generation);
        registry.register_services(&id, first.generation, &names(&["browser", "files"]));

        let second = registry.open(&id).await;
        registry.record_frame(&id, second.generation);
        assert!(
            registry.services(&registry.local, &id).is_empty(),
            "the replacement starts with none of the old channel's names"
        );
        // A late frame from the replaced socket cannot put them back.
        registry.register_services(&id, first.generation, &names(&["stale"]));
        assert!(registry.services(&registry.local, &id).is_empty());

        registry.register_services(&id, second.generation, &names(&["terminal"]));
        assert_eq!(
            registry.services(&registry.local, &id),
            names(&["terminal"])
        );

        registry
            .close(&id, second.generation, &second.pending)
            .await;
        assert!(registry.services(&registry.local, &id).is_empty());
    }

    #[tokio::test]
    async fn services_expire_with_presence() {
        let (registry, clock) = registry_with_clock(1_000_000);
        let id = device_id();
        let open = registry.open(&id).await;
        registry.record_frame(&id, open.generation);
        registry.register_services(&id, open.generation, &names(&["terminal"]));
        assert_eq!(
            registry.services(&registry.local, &id),
            names(&["terminal"])
        );

        clock.fetch_add(200_000, Ordering::Relaxed);
        assert!(
            !registry.online_for(&registry.local, &id),
            "a channel silent past the presence window is offline"
        );
        assert!(
            registry.services(&registry.local, &id).is_empty(),
            "a channel silent past the presence window no longer serves its names"
        );
        assert!(
            lock(&registry.directory)
                .list(&registry.local, &id)
                .is_empty(),
            "the stale directory row was dropped, not kept"
        );
    }

    /// A silent channel is offline for its own workspace too, and reading it drops its row.
    #[tokio::test]
    async fn a_silent_channel_is_offline_and_its_directory_row_is_dropped() {
        let (registry, clock) = registry_with_clock(1_000_000);
        let a = ws(1);
        let id = device_id();
        registry.admit_for(&id, &a);
        let open = registry.open(&id).await;
        registry.record_frame(&id, open.generation);
        registry.register_services(&id, open.generation, &names(&["terminal"]));
        assert_eq!(registry.services(&a, &id), names(&["terminal"]));

        clock.fetch_add(200_000, Ordering::Relaxed);
        assert!(!registry.online_for(&a, &id));
        assert!(registry.services(&a, &id).is_empty());
        assert!(lock(&registry.directory).list(&a, &id).is_empty());
    }

    /// Closing the channel removes its directory row: a name that outlived its channel would
    /// resolve to a machine that is no longer serving it.
    #[tokio::test]
    async fn a_disconnected_channel_leaves_no_directory_row() {
        let (registry, _clock) = registry_with_clock(1_000_000);
        let a = ws(1);
        let id = device_id();
        registry.admit_for(&id, &a);
        let open = registry.open(&id).await;
        registry.record_frame(&id, open.generation);
        registry.register_services(&id, open.generation, &names(&["terminal"]));
        assert_eq!(registry.services(&a, &id), names(&["terminal"]));

        registry.disconnect(&id);
        assert!(!registry.online_for(&a, &id));
        assert!(registry.services(&a, &id).is_empty());
        assert!(lock(&registry.directory).list(&a, &id).is_empty());
    }

    /// The applied-epoch ledger belongs to a registration, not to a device id for the process
    /// lifetime: a channel that ends takes its entry with it.
    #[tokio::test]
    async fn a_closed_channel_leaves_no_applied_epoch() {
        let (registry, _clock) = registry_with_clock(1_000_000);
        let id = device_id();
        registry.admit_for(&id, &registry.local);
        let open = registry.open(&id).await;
        registry.record_frame(&id, open.generation);
        registry.record_applied_epoch(&id, 7);
        assert_eq!(registry.applied_epoch(&id), Some(7));

        registry.close(&id, open.generation, &open.pending).await;
        assert_eq!(registry.applied_epoch(&id), None);
    }

    /// A revoked device's entry goes with the registration the operator removed.
    #[tokio::test]
    async fn a_revoked_channel_leaves_no_applied_epoch() {
        let (registry, _clock) = registry_with_clock(1_000_000);
        let id = device_id();
        registry.admit_for(&id, &registry.local);
        let open = registry.open(&id).await;
        registry.record_frame(&id, open.generation);
        registry.record_applied_epoch(&id, 3);

        registry.disconnect(&id);
        assert_eq!(registry.applied_epoch(&id), None);
    }

    /// The view is one workspace's: its own devices are rows, another workspace's channel is not
    /// a row at all. An empty workspace is an empty view, not an error or a default row.
    #[tokio::test]
    async fn a_presence_view_names_only_the_callers_workspace() {
        let (registry, _clock) = registry_with_clock(1_000_000);
        let a = ws(1);
        let b = ws(2);
        let a_id = "a1".repeat(32);
        let b_id = "b2".repeat(32);
        for (id, workspace) in [(&a_id, &a), (&b_id, &b)] {
            registry.admit_for(id, workspace);
            let open = registry.open(id).await;
            registry.record_frame(id, open.generation);
            registry.register_services(id, open.generation, &names(&["terminal"]));
        }

        let view_a = registry.presence_view(&a);
        assert_eq!(view_a.window_ms, PRESENCE_WINDOW.as_millis() as u64);
        assert!(!view_a.truncated);
        assert_eq!(
            view_a
                .devices
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            [a_id.as_str()],
            "A's view names A's device only"
        );
        let row = view_a.row(&a_id).expect("A's own row");
        assert!(row.online);
        assert_eq!(row.services, names(&["terminal"]));
        assert!(
            view_a.row(&b_id).is_none(),
            "B is absent, not listed offline"
        );

        let view_b = registry.presence_view(&b);
        assert_eq!(
            view_b
                .devices
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            [b_id.as_str()]
        );

        // A workspace no channel belongs to: an honest empty answer with the window still stated.
        let empty = registry.presence_view(&ws(9));
        assert!(empty.devices.is_empty());
        assert!(!empty.truncated);
        assert_eq!(empty.window_ms, PRESENCE_WINDOW.as_millis() as u64);
    }

    /// A device another workspace owns reads exactly like one that does not exist: no row, no
    /// error, no field that could tell "foreign" from "unknown". And the foreign read changes
    /// nothing about the owner's registration.
    #[tokio::test]
    async fn a_foreign_workspace_device_is_absent_not_denied() {
        let (registry, _clock) = registry_with_clock(1_000_000);
        let a = ws(1);
        let b = ws(2);
        let id = device_id();
        registry.admit_for(&id, &b);
        let open = registry.open(&id).await;
        registry.record_frame(&id, open.generation);
        registry.register_services(&id, open.generation, &names(&["terminal"]));

        let unknown = "ff".repeat(32);
        assert_eq!(
            registry.presence_view(&a).row(&id),
            registry.presence_view(&a).row(&unknown),
            "a foreign id and an unknown id answer the same"
        );
        assert!(registry.presence_view(&a).row(&id).is_none());
        assert!(
            registry.presence_view(&b).row(&id).expect("B's row").online,
            "the owner still reads its channel"
        );
        assert_eq!(
            registry.services(&b, &id),
            names(&["terminal"]),
            "A's read did not touch B's row"
        );
    }

    /// An offline device keeps its row (the channel was known) but loses presence and services;
    /// the moment of the last frame is a fact about the past and stays.
    #[tokio::test]
    async fn an_offline_device_is_listed_offline_without_services() {
        let (registry, clock) = registry_with_clock(1_000_000);
        let a = ws(1);
        let id = device_id();
        registry.admit_for(&id, &a);
        let open = registry.open(&id).await;
        registry.record_frame(&id, open.generation);
        registry.register_services(&id, open.generation, &names(&["terminal"]));

        clock.fetch_add(200_000, Ordering::Relaxed);
        let view = registry.presence_view(&a);
        let row = view.row(&id).expect("a known channel is still a row");
        assert!(!row.online, "silent past the window is offline");
        assert!(row.services.is_empty(), "an offline channel serves nothing");
        assert_eq!(
            row.last_frame_ms,
            Some(1_000_000),
            "the last moment is unchanged"
        );
        assert!(
            lock(&registry.directory).list(&a, &id).is_empty(),
            "the stale directory row was dropped, not kept"
        );
    }

    /// The view's row bound is the documented constant, and the cut is said out loud: a fleet over
    /// it gets `truncated`, never a silently short answer.
    #[tokio::test]
    async fn the_presence_view_is_bounded_and_truncation_is_explicit() {
        assert_eq!(MAX_PRESENCE_ROWS, 1024);
        let (registry, _clock) = registry_with_clock(1_000_000);
        let a = ws(1);
        for index in 0..3u8 {
            let id = format!("{index:02x}").repeat(32);
            registry.admit_for(&id, &a);
            let open = registry.open(&id).await;
            registry.record_frame(&id, open.generation);
        }

        let whole = registry.presence_view_capped(&a, 3);
        assert_eq!(whole.devices.len(), 3);
        assert!(!whole.truncated);

        let cut = registry.presence_view_capped(&a, 2);
        assert_eq!(cut.devices.len(), 2, "at most the cap is carried");
        assert!(cut.truncated, "a larger fleet says it was cut");
        // Sorted, so the cut is deterministic rather than map order.
        assert_eq!(cut.devices[0].id, "00".repeat(32));
        assert_eq!(cut.devices[1].id, "01".repeat(32));
    }

    /// A registration belongs to the workspace that owns the channel. A `workspace`
    /// member in the frame is an unknown member, not a fact, so it changes nothing.
    #[tokio::test]
    async fn a_service_registration_lands_under_the_channels_owner() {
        let (registry, _clock) = registry_with_clock(1_000_000);
        let a = crate::workspace::Workspace::fixture(1).id;
        let b = crate::workspace::Workspace::fixture(2).id;
        let id = device_id();
        registry.admit_for(&id, &a);
        let open = registry.open(&id).await;
        registry.record_frame(&id, open.generation);

        // The frame names B, but the row is the owner's: A.
        let frame = status(json!({
            "workspace": b.as_hex(),
            "services": { "v": 1, "names": ["terminal"] },
        }));
        let services = frame.services.expect("the registration is read");
        registry.register_services(&id, open.generation, &services);

        assert_eq!(
            registry.services(&a, &id),
            names(&["terminal"]),
            "A owns the row"
        );
        assert!(
            registry.services(&b, &id).is_empty(),
            "B's directory never holds A's channel"
        );
        assert!(
            registry
                .route_service(&b, &names(&["terminal"])[0])
                .is_empty(),
            "a name registered under A never routes in B"
        );

        // The B-path twin: the same registration on B's own channel lands in B.
        let b_id = "cd".repeat(32);
        registry.admit_for(&b_id, &b);
        let b_open = registry.open(&b_id).await;
        registry.record_frame(&b_id, b_open.generation);
        registry.register_services(&b_id, b_open.generation, &names(&["terminal"]));
        assert_eq!(
            registry.services(&b, &b_id),
            names(&["terminal"]),
            "B owns its own row"
        );
        assert!(
            registry.services(&a, &b_id).is_empty(),
            "A never sees B's row"
        );
    }

    #[tokio::test]
    async fn a_registration_over_the_cap_keeps_the_previous_set() {
        let (registry, _clock) = registry_with_clock(1_000_000);
        let id = device_id();
        let open = registry.open(&id).await;
        registry.record_frame(&id, open.generation);
        let full: Vec<ServiceName> = (0..crate::directory::MAX_SERVICES_PER_DEVICE)
            .map(|index| ServiceName::parse(&format!("svc-{index:02}")).expect("valid"))
            .collect();
        registry.register_services(&id, open.generation, &full);
        assert_eq!(registry.services(&registry.local, &id).len(), full.len());

        let mut one_more = full.clone();
        one_more.push(ServiceName::parse("one-more").expect("valid"));
        registry.register_services(&id, open.generation, &one_more);
        assert_eq!(
            registry.services(&registry.local, &id),
            full,
            "a refused registration changes nothing"
        );
    }

    /// A service name routes to the devices of one workspace that registered it, and to nothing
    /// from another workspace - even when the device id and the name are the same.
    #[tokio::test]
    async fn route_service_answers_inside_one_workspace_only() {
        let (registry, _clock) = registry_with_clock(1_000_000);
        let a = crate::workspace::Workspace::fixture(1).id;
        let b = crate::workspace::Workspace::fixture(2).id;
        let first = "aa".repeat(32);
        let second = "bb".repeat(32);
        let foreign = "cc".repeat(32);
        for (id, workspace) in [(&first, &a), (&second, &a), (&foreign, &b)] {
            registry.admit_for(id, workspace);
            let open = registry.open(id).await;
            registry.record_frame(id, open.generation);
            registry.register_services(id, open.generation, &names(&["files"]));
        }

        assert_eq!(
            registry.route_service(&a, &names(&["files"])[0]),
            vec![first.clone(), second.clone()],
            "only workspace A's devices, sorted"
        );
        assert_eq!(
            registry.route_service(&b, &names(&["files"])[0]),
            vec![foreign],
            "B sees only its own device"
        );
        assert!(registry
            .route_service(&a, &names(&["terminal"])[0])
            .is_empty());
    }

    /// Presence is the evidence a service is still served: a silent channel never routes a call,
    /// and its stale row is dropped on the way.
    #[tokio::test]
    async fn route_service_drops_a_row_whose_channel_is_gone() {
        let (registry, clock) = registry_with_clock(1_000_000);
        let a = crate::workspace::Workspace::fixture(1).id;
        let id = device_id();
        registry.admit_for(&id, &a);
        let open = registry.open(&id).await;
        registry.record_frame(&id, open.generation);
        registry.register_services(&id, open.generation, &names(&["terminal"]));
        assert_eq!(
            registry.route_service(&a, &names(&["terminal"])[0]),
            vec![id.clone()]
        );

        clock.fetch_add(200_000, Ordering::Relaxed);
        assert!(
            registry
                .route_service(&a, &names(&["terminal"])[0])
                .is_empty(),
            "a channel silent past the presence window routes nothing"
        );
        assert!(
            registry.services(&a, &id).is_empty(),
            "the stale row was dropped, not kept"
        );
    }

    // ---- C1-4b: the principal credential rides the console's outbound frame (RED first) ----

    use crate::mcp::test_support::credential;

    /// A request under a principal credential writes that credential, and only it, on the frame.
    #[tokio::test]
    async fn a_principal_request_carries_the_credential_and_no_grant_or_token() {
        let registry = Arc::new(ChannelRegistry::with_timeouts(
            Duration::from_millis(500),
            Duration::from_millis(500),
        ));
        let id = device_id();
        let mut device = registry.open_for_test(&id).await;
        let credential = credential(&"ab".repeat(32));
        let call = {
            let registry = Arc::clone(&registry);
            let id = id.clone();
            let credential = credential.clone();
            tokio::spawn(async move {
                registry
                    .request(
                        &id,
                        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call" }),
                        &RequestAuth::Principal(&credential),
                        "console-abc-7",
                    )
                    .await
            })
        };

        let frame = tokio::time::timeout(Duration::from_secs(2), device.next_frame())
            .await
            .expect("the console writes a frame");
        assert_eq!(frame["trace"], json!("console-abc-7"), "{frame}");
        assert_eq!(
            frame["principal"],
            credential.to_value(),
            "the credential is forwarded whole - claims, holder, proof and both signatures"
        );
        assert!(frame.get("grant").is_none(), "one authority: {frame}");
        assert!(frame.get("token").is_none(), "one authority: {frame}");

        device.answer(
            frame["id"].as_u64().expect("the frame has an id"),
            Ok(json!({ "jsonrpc": "2.0", "id": 1, "result": { "ok": true } })),
        );
        let answer = call
            .await
            .expect("the request task")
            .expect("the device answered");
        assert_eq!(
            answer,
            Reply::Result(json!({ "jsonrpc": "2.0", "id": 1, "result": { "ok": true } }))
        );
    }

    /// The follow frame (terminal subscription) is the second frame writer, and it carries the
    /// same authority member.
    #[tokio::test]
    async fn a_principal_follow_carries_the_credential_too() {
        let registry = Arc::new(ChannelRegistry::with_timeouts(
            Duration::from_millis(500),
            Duration::from_millis(500),
        ));
        let id = device_id();
        let workspace = crate::workspace::Workspace::fixture(1).id;
        registry.admit_for(&id, &workspace);
        let mut device = registry.open_for_test(&id).await;
        let credential = credential(&"ab".repeat(32));
        let call = {
            let registry = Arc::clone(&registry);
            let id = id.clone();
            let credential = credential.clone();
            tokio::spawn(async move {
                registry
                    .subscribe_for(
                        &id,
                        "session-1",
                        0,
                        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call" }),
                        &RequestAuth::Principal(&credential),
                        "console-abc-8",
                        &workspace,
                    )
                    .await
            })
        };

        let frame = tokio::time::timeout(Duration::from_secs(2), device.next_frame())
            .await
            .expect("the console writes a frame");
        assert_eq!(frame["principal"], credential.to_value(), "{frame}");
        assert!(frame.get("grant").is_none(), "{frame}");
        assert!(frame.get("token").is_none(), "{frame}");
        device.answer(
            frame["id"].as_u64().expect("the frame has an id"),
            Ok(json!({ "jsonrpc": "2.0", "id": 1, "result": {} })),
        );
        let (_, _stream, reply) = call
            .await
            .expect("the request task")
            .expect("the device answered");
        assert_eq!(
            reply,
            Reply::Result(json!({ "jsonrpc": "2.0", "id": 1, "result": {} }))
        );
    }

    /// The console has no pin, so it cannot turn the assertion's claims into a local allow-list:
    /// the one device-side `authorize` pass is the decision, and the local pre-check permits all.
    #[test]
    fn a_principal_credential_is_not_a_second_local_authorize() {
        let credential = credential(&"ab".repeat(32));
        assert_eq!(
            RequestAuth::Principal(&credential).tools(),
            ["*".to_owned()]
        );
    }

    // --- C3-6 N2: channel-side stream ingress (l432 R-N2-10, C1(A) pump wiring) ---

    #[tokio::test]
    async fn entry_stream_up_frame_routes_to_receive_arm_once() {
        let registry = ChannelRegistry::new();
        let seen: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_up = Arc::clone(&seen);
        registry.install_entry_stream(
            Arc::new(|_, _, _| Box::pin(async move { None })),
            Arc::new(move |key, _up| {
                seen_up
                    .lock()
                    .unwrap()
                    .push(key.map(|key| key.target().to_owned()));
            }),
        );
        let (pump_tx, _pump_rx) =
            mpsc::channel::<(u64, PumpItem)>(crate::channels::CHANNEL_CAPACITY);
        let mut registrations: HashMap<u64, StreamRegistration> = HashMap::new();
        registrations.insert(
            7,
            StreamRegistration {
                feed_key: Some(crate::entry::FeedKey::new("cdp-1")),
                cursor: Some(42),
            },
        );
        let mut tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();
        let frame = |id: u64, up: Value| json!({ "id": id, "entry_stream_up": up }).to_string();
        let ingress = registry
            .entry_ingress(
                "device-1",
                &frame(7, json!({"v": 1, "body": {"keyframe": true}})),
                &pump_tx,
                &mut registrations,
                &mut tasks,
            )
            .await;
        assert!(matches!(ingress, EntryIngress::Handled));
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            [Some("cdp-1".to_owned())],
            "the upstream frame reaches the receive arm exactly once, with its feed key"
        );
        // An unknown frame shape forwards nothing and is still intercepted.
        let ingress = registry
            .entry_ingress(
                "device-1",
                &frame(7, json!({"v": 9, "body": {"keyframe": true}})),
                &pump_tx,
                &mut registrations,
                &mut tasks,
            )
            .await;
        assert!(matches!(ingress, EntryIngress::Handled));
        assert_eq!(
            seen.lock().unwrap().len(),
            1,
            "no second route for a bad shape"
        );
        // An ownerless id reaches the arm with no key (zero-forward there).
        let ingress = registry
            .entry_ingress(
                "device-1",
                &frame(8, json!({"v": 1, "body": {"keyframe": true}})),
                &pump_tx,
                &mut registrations,
                &mut tasks,
            )
            .await;
        assert!(matches!(ingress, EntryIngress::Handled));
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            [Some("cdp-1".to_owned()), None]
        );
        // A non-entry frame passes through to the answer parser untouched.
        let ingress = registry
            .entry_ingress(
                "device-1",
                "{\"id\":1,\"result\":{}}",
                &pump_tx,
                &mut registrations,
                &mut tasks,
            )
            .await;
        assert!(matches!(ingress, EntryIngress::PassThrough));
    }

    #[tokio::test]
    async fn entry_stream_request_spawns_through_the_pump_channel() {
        let registry = ChannelRegistry::new();
        // Scripted stream arm: one chunk through the sink, then opened (None).
        registry.install_entry_stream(
            Arc::new(|_, _, sink| {
                Box::pin(async move {
                    let frame = summrise_protocol::EntryStreamFrame {
                        v: summrise_protocol::ENTRY_CALL_VERSION,
                        kind: summrise_protocol::StreamKind::Chunk,
                        seq: 0,
                        body_b64: Some("eA==".to_owned()),
                        code: None,
                    };
                    assert!(sink(frame).await, "the pump channel accepts the chunk");
                    None
                })
            }),
            Arc::new(|_, _| {}),
        );
        let (pump_tx, mut pump_rx) =
            mpsc::channel::<(u64, PumpItem)>(crate::channels::CHANNEL_CAPACITY);
        let mut registrations: HashMap<u64, StreamRegistration> = HashMap::new();
        let mut tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();
        let text = json!({
            "id": 11,
            "entry": {
                "v": 1,
                "op": summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                "body": {
                    "schema": "entry.request.v1",
                    "method": "GET",
                    "route": "ops.frames",
                    "path": "/ops/frames",
                    "query": "target=cdp-1",
                    "headers": {},
                    "body_b64": null,
                    "assertion": "x",
                    "entry_device": "cd".repeat(32),
                    "request_id": "0123456789abcdef0123456789abcdef",
                    "cursor": 42
                }
            }
        })
        .to_string();
        let ingress = registry
            .entry_ingress("device-1", &text, &pump_tx, &mut registrations, &mut tasks)
            .await;
        assert!(matches!(ingress, EntryIngress::Handled));
        assert_eq!(
            tasks.len(),
            1,
            "the stream task was spawned, not awaited inline"
        );
        let registration = registrations.get(&11).expect("registered at open");
        assert_eq!(
            registration.feed_key.as_ref().map(|key| key.target()),
            Some("cdp-1"),
            "stream_id -> FeedKey minimal registration (N3 same-shape table key)"
        );
        assert_eq!(
            registration.cursor,
            Some(42),
            "the cursor registers as passthrough"
        );
        let pumped = tokio::time::timeout(tokio::time::Duration::from_secs(5), pump_rx.recv())
            .await
            .expect("the pump delivers")
            .expect("a pump item");
        assert_eq!(pumped.0, 11, "the pump fills the opening frame id");
        assert!(matches!(pumped.1, PumpItem::Stream(_)));
        for task in tasks {
            task.await.expect("the stream task joins");
        }
    }

    #[tokio::test]
    async fn two_streams_pump_with_frame_id_isolation() {
        let registry = ChannelRegistry::new();
        registry.install_entry_stream(
            Arc::new(|_, _, sink| {
                Box::pin(async move {
                    let frame = summrise_protocol::EntryStreamFrame {
                        v: summrise_protocol::ENTRY_CALL_VERSION,
                        kind: summrise_protocol::StreamKind::Chunk,
                        seq: 0,
                        body_b64: Some("eA==".to_owned()),
                        code: None,
                    };
                    assert!(sink(frame).await, "the pump channel accepts the chunk");
                    None
                })
            }),
            Arc::new(|_, _| {}),
        );
        let (pump_tx, mut pump_rx) =
            mpsc::channel::<(u64, PumpItem)>(crate::channels::CHANNEL_CAPACITY);
        let mut registrations: HashMap<u64, StreamRegistration> = HashMap::new();
        let mut tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();
        let request = |id_target: (u64, &str)| {
            let (id, target) = id_target;
            json!({
                "id": id,
                "entry": {
                    "v": 1,
                    "op": summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                    "body": {
                        "schema": "entry.request.v1",
                        "method": "GET",
                        "route": "ops.frames",
                        "path": "/ops/frames",
                        "query": format!("target={target}"),
                        "headers": {},
                        "body_b64": null,
                        "assertion": "x",
                        "entry_device": "cd".repeat(32),
                        "request_id": "0123456789abcdef0123456789abcdef"
                    }
                }
            })
            .to_string()
        };
        for pair in [(11_u64, "cdp-1"), (12_u64, "cdp-2")] {
            let ingress = registry
                .entry_ingress(
                    "device-1",
                    &request(pair),
                    &pump_tx,
                    &mut registrations,
                    &mut tasks,
                )
                .await;
            assert!(matches!(ingress, EntryIngress::Handled));
        }
        assert_eq!(
            tasks.len(),
            2,
            "both stream tasks spawned, never awaited inline"
        );
        assert_eq!(
            registrations
                .get(&11)
                .expect("first registered")
                .feed_key
                .as_ref()
                .map(|key| key.target()),
            Some("cdp-1")
        );
        assert_eq!(
            registrations
                .get(&12)
                .expect("second registered")
                .feed_key
                .as_ref()
                .map(|key| key.target()),
            Some("cdp-2")
        );
        let mut ids = Vec::new();
        for _ in 0..2 {
            let (id, item) =
                tokio::time::timeout(tokio::time::Duration::from_secs(5), pump_rx.recv())
                    .await
                    .expect("the pump delivers")
                    .expect("a pump item");
            assert!(matches!(item, PumpItem::Stream(_)));
            ids.push(id);
        }
        ids.sort_unstable();
        assert_eq!(
            ids,
            [11, 12],
            "each chunk rides its own frame id through the one pump"
        );
        for task in tasks {
            task.await.expect("the stream task joins");
        }
    }
}

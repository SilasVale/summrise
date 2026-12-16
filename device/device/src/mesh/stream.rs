//! The mesh target's stream production (C5a-S3 terminal stream + S3b journal follow).
//!
//! One `Kind::Req` frame carrying an `entry` (`stream.request`) open is admitted
//! once — the same route/principal/peer doors as the unary pass, in
//! [`crate::remote::admit_mesh_stream`] — and then produced by one task under that
//! one admission: `Kind::Stream` frames carrying `entry_stream` chunks
//! (`seq` 0,1,2…), a refusal before the first chunk as a `Kind::Res` error in the
//! unary answer's exact shape, and exactly one audit begin/end pair spanning the
//! whole stream (begin at open, end at the terminal frame or on disconnect).
//!
//! Two internal routes are produced here:
//!
//! - `terminal.stream` (`terminal.read`): the console terminal stream's SSE byte
//!   shape, replicated by the producer (design Q7, Lead recommendation): `output`
//!   events carry `{data, cursor}`, `end` carries `{cursor, exit_code, signal}`, and
//!   a mid-stream read fault carries `{sentence, status}` and ends the stream — as
//!   the console pump in `device/console/src/http/terminal_stream.rs` emits them
//!   today.
//! - `events.follow` (`journal.read`, S3b): one journal follow on the node's own
//!   `summrise-bus`, streamed as the JSON objects of [`crate::entry::events::wire`]
//!   (`hello` first, then an optional `reset`, verbatim journal `row`s and a
//!   `heartbeat` every [`crate::entry::events::wire::NODE_HEARTBEAT`]). The hub's
//!   entry dials it and merges it into `/events`.
//!
//! A stream open naming another route is refused closed, never silently answered
//! unary. The old `/ops/frames` stream retired with the Ops surface (final-architecture
//! 2026-12-15 §1.3).

use super::*;

use base64::Engine as _;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;
use summrise_protocol::{
    EntryCall, EntryStreamFrame, StreamKind, ENTRY_CALL_VERSION, ENTRY_OP_STREAM_REQUEST,
};

use crate::capabilities::terminal::{PtyError, SessionId};
use crate::entry::events::wire;
use crate::entry::upstream::{MeshStreamSource, StreamFail, STREAM_CHANNEL_SLOTS};
use crate::mcp::Arrival;

/// The tool a terminal stream performs and is audited under: the read its chunks
/// come from, named as the console's follow names it.
pub(super) const STREAM_TOOL: &str = "terminal.read";

/// The tool the journal follow performs and is audited under: the journal capability's
/// page read (no new grant vocabulary).
pub(crate) const EVENT_TOOL: &str = wire::EVENT_FOLLOW_TOOL;

/// The terminal stream route this target produces.
const TERMINAL_STREAM_ROUTE: &str = "terminal.stream";

/// Bytes of terminal output one parked read may carry into one chunk. The mesh
/// frame cap (1 MiB) is the binding limit — a chunk's base64 plus the SSE/JSON
/// escaping around it must fit — so the page stays well under it (design Q4).
const STREAM_PAGE_BYTES: usize = 64 * 1024;

/// How long one producer read parks before it re-checks revocation and
/// cancellation. Output wakes the park immediately (the ring's notifier), so this
/// bounds only the quiet-stream recheck latency.
const STREAM_PARK: Duration = Duration::from_secs(1);

/// Whether a request payload is a stream open: an `entry` member naming the
/// `stream.request` op. The check is structural on purpose — a malformed open
/// still takes the stream path so it is refused closed and audited, never dropped
/// into the unary answer. Anything else keeps the unary path's behavior.
pub(super) fn is_stream_open(payload: &Value) -> bool {
    payload
        .get("entry")
        .and_then(Value::as_object)
        .and_then(|entry| entry.get("op"))
        .and_then(Value::as_str)
        == Some(ENTRY_OP_STREAM_REQUEST)
}

/// What answering one stream open decided.
pub(super) enum StreamOpen {
    /// Admit and produce: the producer task owns everything from here.
    Opened(OpenedStream),
    /// Refuse before any chunk: send this `Kind::Res` payload.
    Refuse(Value),
}

/// The admitted stream a producer will run.
pub(super) enum OpenedStream {
    /// A terminal session follow under `terminal.read`.
    Terminal {
        /// The session whose ring the producer reads.
        session: SessionId,
        /// The byte cursor the follow resumes from.
        cursor: u64,
        /// The open audit line's id; the producer closes it.
        audit_id: u64,
    },
    /// A journal follow under `journal.read`.
    Events {
        /// The `from_seq` cursor the follow starts at (0 = bounded tail).
        cursor: u64,
        /// The open audit line's id; the producer closes it.
        audit_id: u64,
    },
}

/// Answer one stream-open frame up to (but not including) production: validate
/// the closed `entry.request.v1` shape, run the one admission, check the route's
/// own preconditions can be read, and open the stream's one audit pair.
///
/// Route dispatch: `terminal.stream` is the terminal producer under
/// `terminal.read`; `events.follow` is the journal follow under `journal.read`.
/// Any other route is refused closed, never answered unary.
///
#[allow(clippy::too_many_arguments)] // one argument per admission fact, as answer()
pub(super) async fn answer_stream_open(
    server: &DeviceServer,
    key: &VerifyingKey,
    device_id: &str,
    peer: &str,
    frame: &Frame,
    id_in_use: bool,
) -> StreamOpen {
    let request_id = frame.payload.get("id").cloned().unwrap_or(Value::Null);
    // S2: the entry's stream trace rides the open payload at the top level (the `trace` member of
    // the same wire `Frame` shape the unary doors use). It joins the target's allow/deny audit
    // pair to the entry's one `entry_route` row; absent (S3/S3b callers and `events.follow`),
    // every audit row keeps its previous shape with no `call`.
    let trace = frame
        .payload
        .get("trace")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let trace = trace.as_deref();
    let refuse =
        |server: &DeviceServer, tool: &'static str, kind: &'static str, message: &'static str| {
            let server = server.clone();
            let peer = peer.to_owned();
            let request_id = request_id.clone();
            async move {
                server
                    .audit_stream_refused(tool, kind, Arrival::Mesh, Some(&peer), trace)
                    .await;
                StreamOpen::Refuse(json!({
                    "id": request_id,
                    "error": remote::jsonrpc_error(
                        request_id,
                        remote::GRANT_REFUSAL_CODE,
                        message,
                    ),
                }))
            }
        };

    let Some(entry_value) = frame.payload.get("entry") else {
        return refuse(
            server,
            STREAM_TOOL,
            "malformed",
            "the stream request is malformed",
        )
        .await;
    };
    let call: EntryCall = match serde_json::from_value::<EntryCall>(entry_value.clone()) {
        Ok(call) if call.op == ENTRY_OP_STREAM_REQUEST => call,
        _ => {
            return refuse(
                server,
                STREAM_TOOL,
                "malformed",
                "the stream request is malformed",
            )
            .await
        }
    };
    if call.validate().is_err() {
        return refuse(
            server,
            STREAM_TOOL,
            "malformed",
            "the stream request is malformed",
        )
        .await;
    }
    let body = &call.body;
    let text = |name: &str| body.get(name).and_then(Value::as_str);
    let route_name = text("route").unwrap_or_default();
    // The route decides the tool its refusals and its audit pair are named under: a malformed
    // open (before any route is read) stays on the stream's historical tool; a follow is
    // `journal.read`, the read it performs.
    let tool: &'static str = if route_name == wire::EVENT_FOLLOW_ROUTE {
        EVENT_TOOL
    } else {
        STREAM_TOOL
    };
    let path = text("path").unwrap_or_default().to_owned();
    let method = text("method").unwrap_or("GET").to_owned();
    let cursor = body.get("cursor").and_then(Value::as_u64).unwrap_or(0);

    enum RouteKind {
        Terminal(SessionId),
        Events,
    }
    let kind = match route_name {
        TERMINAL_STREAM_ROUTE => {
            // `/terminal/:device/:session/stream`: the device segment must name this
            // device (the route door already binds the route's target here; the path is
            // the caller's own claim and gets the same expected-device check S1 makes).
            let segments: Vec<&str> = path.split('/').collect();
            let (path_device, path_session) = match segments.as_slice() {
                ["", "terminal", device, session, "stream"] => (*device, *session),
                _ => {
                    return refuse(
                        server,
                        STREAM_TOOL,
                        "malformed",
                        "the stream path is malformed",
                    )
                    .await;
                }
            };
            if path_device != device_id {
                return refuse(
                    server,
                    STREAM_TOOL,
                    "grant_device_mismatch",
                    "the stream names a different device",
                )
                .await;
            }
            let Some(session) = SessionId::parse(path_session) else {
                return refuse(
                    server,
                    STREAM_TOOL,
                    "malformed",
                    "the stream session id is malformed",
                )
                .await;
            };
            RouteKind::Terminal(session)
        }
        wire::EVENT_FOLLOW_ROUTE => {
            // `/events`: the page route the follow serves; the binding carries the cursor.
            if method != "GET" || path != wire::EVENT_FOLLOW_PATH {
                return refuse(server, tool, "malformed", "the follow request is malformed").await;
            }
            RouteKind::Events
        }
        _ => {
            return refuse(
                server,
                STREAM_TOOL,
                "unsupported_route",
                "this stream route is not served over the mesh yet",
            )
            .await;
        }
    };
    if id_in_use {
        return refuse(
            server,
            tool,
            "stream_id_in_use",
            "this frame id already carries a stream",
        )
        .await;
    }

    let remote_frame: RemoteFrame = match serde_json::from_value(frame.payload.clone()) {
        Ok(frame) => frame,
        Err(error) => {
            eprintln!("summrise-device: a mesh peer sent a malformed stream frame: {error}");
            return refuse(server, tool, "malformed", "the stream request is malformed").await;
        }
    };
    // S5 P4 retired `SUMMRISE_P5_MESH`: a frame carrying a route binds it, always.
    let route = frame.payload.get("route").map(|value| RouteDoor {
        route: value,
        peer,
        pin: crate::node::current_pin(),
    });
    // The stream door target is the temporary Q2 default: the unary `mcp:` door.
    // A dedicated stream door changes what assertions are minted for and is the
    // operator's ruling to make (design §7 Q2).
    let target = format!("mcp:{device_id}");
    // S5 P4 retired `SUMMRISE_C1_VERIFY`: the principal credential is verified, always.
    let principal = remote::PrincipalDoor::new(&target, server.principal_replay(), Some(*key));
    let binding_body = json!({ "cursor": cursor });
    let binding = crate::principal::RequestBinding::PageApi {
        method: &method,
        path: &path,
        body: Some(&binding_body),
    };
    // One admission, once: the admitted identity itself is not needed past this
    // point — the producer runs under the fact of admission, not per chunk.
    let _admitted: remote::StreamAdmitted = match remote::admit_mesh_stream(
        &remote_frame,
        device_id,
        Some(key),
        crate::http::now_ms(),
        server.nonces(),
        Some(&principal),
        route.as_ref(),
        Some(&remote::PeerDoor {
            peer,
            revocations: server.revocations(),
        }),
        &binding,
        tool,
    ) {
        Ok(admitted) => admitted,
        Err(refusal) => {
            server
                .audit_stream_refused(tool, refusal.detail(), Arrival::Mesh, Some(peer), trace)
                .await;
            return StreamOpen::Refuse(json!({
                "id": request_id,
                "error": remote::jsonrpc_error(
                    request_id,
                    remote::GRANT_REFUSAL_CODE,
                    refusal.message(),
                ),
            }));
        }
    };

    match kind {
        RouteKind::Terminal(session) => {
            // The named session and cursor must be readable before the pair opens: an
            // unknown session or a dropped/ahead cursor is a pre-open refusal (a `Res`
            // error and one refused audit pair), never a stream that faults at seq 0.
            if let Err(error) =
                server
                    .terminal_registry()
                    .read_with_limit(&session, cursor, Some(0))
            {
                let kind = match &error {
                    PtyError::UnknownSession { .. } => "unknown_session",
                    PtyError::CursorTooOld { .. } => "cursor_too_old",
                    PtyError::CursorAhead { .. } => "cursor_ahead",
                    _ => "stream_refused",
                };
                return refuse(
                    server,
                    STREAM_TOOL,
                    kind,
                    "the terminal stream cannot be opened",
                )
                .await;
            }
            let args = json!({ "session": session.as_str(), "cursor": cursor }).to_string();
            let Some(audit_id) = server
                .audit_stream_open(STREAM_TOOL, Arrival::Mesh, Some(peer), Some(&args), trace)
                .await
            else {
                // The unary audit gate's rule: no begin line, no work.
                return StreamOpen::Refuse(json!({
                    "id": request_id,
                    "error": remote::jsonrpc_error(
                        request_id,
                        remote::GRANT_REFUSAL_CODE,
                        "the audit log is unwritable",
                    ),
                }));
            };
            StreamOpen::Opened(OpenedStream::Terminal {
                session,
                cursor,
                audit_id,
            })
        }
        RouteKind::Events => {
            // The journal must exist and the cursor must be answerable before the pair opens:
            // a device with no journal, or a cursor past its end, is a pre-open refusal (a
            // `Res` error and one refused audit pair), never a stream that faults at seq 0.
            let Some(bus) = server.bus() else {
                return refuse(
                    server,
                    EVENT_TOOL,
                    "journal_fault",
                    "this device has no event journal",
                )
                .await;
            };
            if wire::plan_follow(&bus, cursor).is_err() {
                return refuse(
                    server,
                    EVENT_TOOL,
                    "cursor_ahead",
                    "the journal cursor is ahead of this device",
                )
                .await;
            }
            let args = json!({ "cursor": cursor }).to_string();
            let Some(audit_id) = server
                .audit_stream_open(EVENT_TOOL, Arrival::Mesh, Some(peer), Some(&args), trace)
                .await
            else {
                return StreamOpen::Refuse(json!({
                    "id": request_id,
                    "error": remote::jsonrpc_error(
                        request_id,
                        remote::GRANT_REFUSAL_CODE,
                        "the audit log is unwritable",
                    ),
                }));
            };
            StreamOpen::Opened(OpenedStream::Events { cursor, audit_id })
        }
    }
}

/// One SSE event in the console pump's byte shape: `event: <name>\ndata: <json>\n\n`.
fn sse_event(name: &str, payload: Value) -> Vec<u8> {
    format!("event: {name}\ndata: {payload}\n\n").into_bytes()
}

fn chunk_frame(seq: u64, bytes: &[u8]) -> EntryStreamFrame {
    EntryStreamFrame {
        v: ENTRY_CALL_VERSION,
        kind: StreamKind::Chunk,
        seq,
        body_b64: Some(crate::mcp::BASE64.encode(bytes)),
        code: None,
    }
}

fn terminal_frame(seq: u64, kind: StreamKind, code: Option<&str>) -> EntryStreamFrame {
    EntryStreamFrame {
        v: ENTRY_CALL_VERSION,
        kind,
        seq,
        body_b64: None,
        code: code.map(str::to_owned),
    }
}

async fn send_stream_frame(
    send: &Arc<tokio::sync::Mutex<summrise_mesh::ChannelSendHalf>>,
    frame_id: u64,
    entry_frame: EntryStreamFrame,
) -> bool {
    let value = match serde_json::to_value(summrise_protocol::Frame::entry_stream(
        frame_id,
        entry_frame,
    )) {
        Ok(value) => value,
        Err(_) => return false,
    };
    let frame = Frame {
        kind: Kind::Stream,
        id: frame_id,
        payload: value,
    };
    send.lock().await.send_frame(&frame).await.is_ok()
}

/// The one downstream sink a terminal stream producer writes through (S2).
///
/// A mesh stream writes `Kind::Stream` frames on its channel; the hub's own device (self target)
/// writes the same `EntryStreamFrame`s into an in-memory bounded channel. One producer loop
/// serves both, so the SSE shapes, revocation re-checks and the one audit pair are identical on
/// both legs.
#[axum::async_trait]
pub(super) trait StreamSink: Send + Sync {
    /// Deliver one frame; `false` means the receiver is gone or full and the producer ends as
    /// closed, never blocking on a slow consumer.
    async fn send(&self, frame: EntryStreamFrame) -> bool;
}

/// The mesh channel sink: today's `send_stream_frame` behind the common sink.
pub(super) struct MeshChannelSink {
    send: Arc<tokio::sync::Mutex<summrise_mesh::ChannelSendHalf>>,
    frame_id: u64,
}

impl MeshChannelSink {
    pub(super) fn new(
        send: Arc<tokio::sync::Mutex<summrise_mesh::ChannelSendHalf>>,
        frame_id: u64,
    ) -> Self {
        MeshChannelSink { send, frame_id }
    }
}

#[axum::async_trait]
impl StreamSink for MeshChannelSink {
    async fn send(&self, frame: EntryStreamFrame) -> bool {
        send_stream_frame(&self.send, self.frame_id, frame).await
    }
}

/// The in-process sink for the hub's own device: a bounded mpsc channel the entry's
/// [`MeshStreamSource`] reads; a full or closed channel ends the stream, never blocks the
/// producer (the same bounded-channel rule the mesh source applies).
struct MpscSink {
    tx: tokio::sync::mpsc::Sender<Result<EntryStreamFrame, StreamFail>>,
}

#[axum::async_trait]
impl StreamSink for MpscSink {
    async fn send(&self, frame: EntryStreamFrame) -> bool {
        self.tx.try_send(Ok(frame)).is_ok()
    }
}

/// Why the hub's own device refused to open the stream: the target's pre-open refusal message.
pub(crate) struct LocalStreamRefusal {
    /// The closed message the target's `Res` refusal carried (never the presented id).
    pub(crate) message: String,
}

/// Serve one terminal stream for the hub's own device in-process (S2).
///
/// Builds the same `{id, entry, grant, subkey?, trace}` open payload a mesh peer would send and
/// runs it through the same [`answer_stream_open`] one-pass admission (no route member is present,
/// so no route door is built; peer = own peer, grant branch still verifies the grant, target, tool,
/// expiry and signature),
/// then spawns the same producer feeding an in-memory bounded channel. No route is minted or
/// checked, no dial happens, and the target's one allow/deny audit pair carries the entry's
/// trace. The caller writes the entry's one `entry_route` row.
#[allow(clippy::too_many_arguments)] // one argument per open fact, as the mesh Frame carries
pub(crate) async fn open_local_terminal_stream(
    server: Arc<DeviceServer>,
    key: Option<VerifyingKey>,
    device_id: &str,
    peer: &str,
    entry: EntryCall,
    grant: &summrise_protocol::GrantEnvelope,
    grant_subkey: Option<&summrise_protocol::SubkeyCertificate>,
    trace: &str,
) -> Result<MeshStreamSource, LocalStreamRefusal> {
    let message = || "the terminal stream cannot be opened".to_owned();
    // No pinned trust means the target cannot verify the child grant: refuse closed, never admit
    // an unverified grant. (Production's hub entry resolves the root anchor before wiring.)
    let Some(key) = key else {
        return Err(LocalStreamRefusal { message: message() });
    };
    let mut payload = serde_json::Map::new();
    payload.insert("id".to_owned(), Value::from(0u64));
    let entry =
        serde_json::to_value(&entry).map_err(|_| LocalStreamRefusal { message: message() })?;
    let grant =
        serde_json::to_value(grant).map_err(|_| LocalStreamRefusal { message: message() })?;
    payload.insert("entry".to_owned(), entry);
    payload.insert("grant".to_owned(), grant);
    if let Some(certificate) = grant_subkey {
        payload.insert("subkey".to_owned(), certificate.to_value());
    }
    payload.insert("trace".to_owned(), Value::String(trace.to_owned()));
    let frame = Frame {
        kind: Kind::Req,
        id: 0,
        payload: Value::Object(payload),
    };
    match answer_stream_open(&server, &key, device_id, peer, &frame, false).await {
        StreamOpen::Opened(OpenedStream::Terminal {
            session,
            cursor,
            audit_id,
        }) => {
            let (tx, rx) = tokio::sync::mpsc::channel(STREAM_CHANNEL_SLOTS);
            let cancelled = Arc::new(AtomicBool::new(false));
            let sink: Arc<dyn StreamSink> = Arc::new(MpscSink { tx });
            tokio::spawn(run_terminal_stream(
                DeviceServer::clone(&server),
                peer.to_owned(),
                device_id.to_owned(),
                session,
                cursor,
                audit_id,
                sink,
                Arc::clone(&cancelled),
            ));
            Ok(MeshStreamSource::from_local_receiver(
                TERMINAL_STREAM_ROUTE.to_owned(),
                rx,
                cancelled,
            ))
        }
        // `terminal.stream` never opens an events follow; treat any other opened shape as a
        // refusal rather than serving a producer the caller did not ask for.
        StreamOpen::Opened(OpenedStream::Events { .. }) => {
            Err(LocalStreamRefusal { message: message() })
        }
        StreamOpen::Refuse(payload) => {
            let message = payload
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("the terminal stream cannot be opened")
                .to_owned();
            Err(LocalStreamRefusal { message })
        }
    }
}

/// Produce one admitted terminal stream until its session ends, it faults, the
/// peer is revoked, or the channel's receive loop ended (the entry went away).
///
/// Owns the stream's audit end: exactly one `end` line is written here, on every
/// exit path. The terminal route is downstream-only: frames relay/upstream is
/// retired with the Ops surface (final-architecture 2026-12-15 §1.3).
#[allow(clippy::too_many_arguments)] // one argument per fact the producer owns
pub(super) async fn run_terminal_stream(
    server: DeviceServer,
    peer: String,
    device_id: String,
    session: SessionId,
    cursor: u64,
    audit_id: u64,
    sink: Arc<dyn StreamSink>,
    cancelled: Arc<AtomicBool>,
) {
    let mut cursor = cursor;
    let mut seq: u64 = 0;
    // (ok, error_kind) the audit end records; set on every exit path below.
    let mut outcome: (bool, Option<&'static str>) = (true, None);
    'produce: loop {
        if cancelled.load(Ordering::SeqCst) {
            outcome = (false, Some("stream_closed"));
            break;
        }
        if server.revocations().is_revoked(&peer) || server.revocations().is_revoked(&device_id) {
            let _ = sink
                .send(terminal_frame(seq, StreamKind::Error, Some("revoked_peer")))
                .await;
            outcome = (false, Some("revoked_peer"));
            break;
        }
        let answer = match server
            .terminal_registry()
            .read_wait_with_limit(&session, cursor, STREAM_PARK, Some(STREAM_PAGE_BYTES))
            .await
        {
            Ok(answer) => answer,
            Err(error) => {
                // The console pump's fault: one `fault` event carrying the refused
                // read's sentence, then the stream ends (its `end` entry frame).
                let payload = json!({ "sentence": error.to_string(), "status": 502 });
                if !sink
                    .send(chunk_frame(seq, &sse_event("fault", payload)))
                    .await
                {
                    outcome = (false, Some("stream_closed"));
                    break 'produce;
                }
                seq += 1;
                let _ = sink.send(terminal_frame(seq, StreamKind::End, None)).await;
                outcome = (false, Some("stream_fault"));
                break;
            }
        };
        cursor = answer.cursor;
        if !answer.data.is_empty() {
            // Revocation is re-checked at publish time (design Q6): a peer revoked
            // while this read parked never receives the chunk it produced.
            if server.revocations().is_revoked(&peer) || server.revocations().is_revoked(&device_id)
            {
                let _ = sink
                    .send(terminal_frame(seq, StreamKind::Error, Some("revoked_peer")))
                    .await;
                outcome = (false, Some("revoked_peer"));
                break;
            }
            let data = String::from_utf8_lossy(&answer.data).into_owned();
            let payload = json!({ "data": data, "cursor": cursor });
            if !sink
                .send(chunk_frame(seq, &sse_event("output", payload)))
                .await
            {
                outcome = (false, Some("stream_closed"));
                break;
            }
            seq += 1;
            continue;
        }
        if !answer.alive {
            // The session ended: one `end` event with its exit facts (the console
            // pump's shape), then the stream's `End` entry frame.
            let end = &answer.end;
            let payload = json!({
                "cursor": cursor,
                "exit_code": end.exit_code.map_or(Value::Null, |code| json!(code)),
                "signal": end.signal.as_ref().map_or(Value::Null, |s| json!(s)),
            });
            if !sink
                .send(chunk_frame(seq, &sse_event("end", payload)))
                .await
            {
                outcome = (false, Some("stream_closed"));
                break;
            }
            seq += 1;
            let _ = sink.send(terminal_frame(seq, StreamKind::End, None)).await;
            break;
        }
        // Empty and alive: the parked read timed out quietly; park again.
    }
    server
        .audit_stream_close(audit_id, outcome.0, outcome.1, Arrival::Mesh, Some(&peer))
        .await;
}

/// Produce one admitted journal follow until the entry goes away, the peer is revoked, a row
/// is too large to send, or the journal's broadcast ends.
///
/// Owns the stream's audit end: exactly one `end` line is written here, on every exit path.
/// Every chunk is one JSON object of [`crate::entry::events::wire`]; `hello` is always first.
#[allow(clippy::too_many_arguments)] // one argument per fact the producer owns
pub(super) async fn run_event_follow(
    server: DeviceServer,
    peer: String,
    device_id: String,
    frame_id: u64,
    cursor: u64,
    audit_id: u64,
    send: Arc<tokio::sync::Mutex<summrise_mesh::ChannelSendHalf>>,
    cancelled: Arc<AtomicBool>,
) {
    let mut seq: u64 = 0;
    let mut outcome: (bool, Option<&'static str>) = (true, None);
    let close = |outcome: (bool, Option<&'static str>)| outcome;

    let Some(bus) = server.bus() else {
        let _ = send_stream_frame(
            &send,
            frame_id,
            terminal_frame(seq, StreamKind::Error, Some("journal_fault")),
        )
        .await;
        let outcome = close((false, Some("journal_fault")));
        server
            .audit_stream_close(audit_id, outcome.0, outcome.1, Arrival::Mesh, Some(&peer))
            .await;
        return;
    };
    let plan = match wire::plan_follow(&bus, cursor) {
        Ok(plan) => plan,
        Err(_) => {
            let _ = send_stream_frame(
                &send,
                frame_id,
                terminal_frame(seq, StreamKind::Error, Some("journal_fault")),
            )
            .await;
            server
                .audit_stream_close(
                    audit_id,
                    false,
                    Some("journal_fault"),
                    Arrival::Mesh,
                    Some(&peer),
                )
                .await;
            return;
        }
    };

    // `hello` is always the first chunk: the hub's open handshake, carrying the journal bounds
    // and the sequence the follow starts at.
    let hello = serde_json::to_vec(&wire::hello_message(&device_id, &plan)).unwrap_or_default();
    if !send_stream_frame(&send, frame_id, chunk_frame(seq, &hello)).await {
        server
            .audit_stream_close(
                audit_id,
                false,
                Some("stream_closed"),
                Arrival::Mesh,
                Some(&peer),
            )
            .await;
        return;
    }
    seq += 1;

    // The lost range (when the cursor fell behind) is announced before any retained row, so a
    // reconnecting page counts the hole before the rows that survived arrive.
    if let Some(reset) = plan.reset {
        let bytes = serde_json::to_vec(&wire::reset_message(&reset)).unwrap_or_default();
        if !send_stream_frame(&send, frame_id, chunk_frame(seq, &bytes)).await {
            server
                .audit_stream_close(
                    audit_id,
                    false,
                    Some("stream_closed"),
                    Arrival::Mesh,
                    Some(&peer),
                )
                .await;
            return;
        }
        seq += 1;
    }

    // Subscribe AFTER the hello/reset chunks so the replay slice starts exactly at `start_seq`
    // and nothing published in between is missed (the subscription's replay reads the record
    // now, and its broadcast half carries anything later).
    let mut subscription = match bus.subscribe(plan.start_seq) {
        Ok(subscription) => subscription,
        Err(_) => {
            let _ = send_stream_frame(
                &send,
                frame_id,
                terminal_frame(seq, StreamKind::Error, Some("journal_fault")),
            )
            .await;
            server
                .audit_stream_close(
                    audit_id,
                    false,
                    Some("journal_fault"),
                    Arrival::Mesh,
                    Some(&peer),
                )
                .await;
            return;
        }
    };
    let mut heartbeat = tokio::time::interval_at(
        tokio::time::Instant::now() + wire::NODE_HEARTBEAT,
        wire::NODE_HEARTBEAT,
    );
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // The channel reader flips `cancelled` when the entry goes away; this tick is what lets a
    // quiet follow notice that within the reader's bounded join (the same 1 s park the terminal
    // producer uses) and write its one audit end.
    let mut cancel_tick = tokio::time::interval(STREAM_PARK);
    cancel_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    cancel_tick.tick().await;

    'produce: loop {
        if cancelled.load(Ordering::SeqCst) {
            outcome = (false, Some("stream_closed"));
            break;
        }
        // Revocation is re-checked before publish and before every heartbeat (S3 Q6): a peer
        // revoked while this follow runs never receives the next row or heartbeat.
        if server.revocations().is_revoked(&peer) || server.revocations().is_revoked(&device_id) {
            let _ = send_stream_frame(
                &send,
                frame_id,
                terminal_frame(seq, StreamKind::Error, Some("revoked_peer")),
            )
            .await;
            outcome = (false, Some("revoked_peer"));
            break;
        }
        tokio::select! {
            _ = cancel_tick.tick() => {
                if cancelled.load(Ordering::SeqCst) {
                    outcome = (false, Some("stream_closed"));
                    break 'produce;
                }
            }
            _ = heartbeat.tick() => {
                let bytes = serde_json::to_vec(&wire::heartbeat_message()).unwrap_or_default();
                if !send_stream_frame(&send, frame_id, chunk_frame(seq, &bytes)).await {
                    outcome = (false, Some("stream_closed"));
                    break 'produce;
                }
                seq += 1;
            }
            next = subscription.next() => match next {
                Some(envelope) => {
                    if server.revocations().is_revoked(&peer)
                        || server.revocations().is_revoked(&device_id)
                    {
                        let _ = send_stream_frame(
                            &send,
                            frame_id,
                            terminal_frame(seq, StreamKind::Error, Some("revoked_peer")),
                        )
                        .await;
                        outcome = (false, Some("revoked_peer"));
                        break 'produce;
                    }
                    let bytes = match serde_json::to_vec(&wire::row_message(&envelope)) {
                        Ok(bytes) => bytes,
                        Err(_) => {
                            let _ = send_stream_frame(
                                &send,
                                frame_id,
                                terminal_frame(seq, StreamKind::Error, Some("journal_fault")),
                            )
                            .await;
                            outcome = (false, Some("journal_fault"));
                            break 'produce;
                        }
                    };
                    // An oversized row is a typed failure, never a truncated row: the mesh frame
                    // cap (1 MiB) must hold the base64 chunk plus the JSON frame around it.
                    if bytes.len() > wire::EVENT_ROW_MAX_BYTES {
                        let _ = send_stream_frame(
                            &send,
                            frame_id,
                            terminal_frame(seq, StreamKind::Error, Some("event_row_too_large")),
                        )
                        .await;
                        outcome = (false, Some("event_row_too_large"));
                        break 'produce;
                    }
                    if !send_stream_frame(&send, frame_id, chunk_frame(seq, &bytes)).await {
                        outcome = (false, Some("stream_closed"));
                        break 'produce;
                    }
                    seq += 1;
                }
                // The journal's broadcast ended: the one clean end, never expected in a running
                // process.
                None => {
                    let _ = send_stream_frame(
                        &send,
                        frame_id,
                        terminal_frame(seq, StreamKind::End, None),
                    )
                    .await;
                    break 'produce;
                }
            }
        }
    }
    server
        .audit_stream_close(audit_id, outcome.0, outcome.1, Arrival::Mesh, Some(&peer))
        .await;
}

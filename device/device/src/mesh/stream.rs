//! The mesh target's stream production (C5a-S3, terminal lane).
//!
//! One `Kind::Req` frame carrying an `entry` (`stream.request`) open is admitted
//! once — the same route/principal/peer doors as the unary pass, in
//! [`crate::remote::admit_mesh_stream`] — and then produced by one task under that
//! one admission: `Kind::Stream` frames carrying `entry_stream` chunks
//! (`seq` 0,1,2…), a refusal before the first chunk as a `Kind::Res` error in the
//! unary answer's exact shape, and exactly one audit begin/end pair spanning the
//! whole stream (begin at open, end at the terminal frame or on disconnect).
//!
//! Only the terminal route is produced here. `/events` is deferred to S3b (the
//! human-activity feed at the hub entry, with its fan-in/cursor/id semantics still
//! to be designed) and keeps its current handler meanwhile; `/ops/frames` is
//! retired with the Ops surface (final-architecture 2026-12-15 §1.3). A stream
//! open naming another route is refused closed, never silently answered unary.
//!
//! The SSE byte shape is the console terminal stream's golden shape, replicated
//! by the producer (design Q7, Lead recommendation): `output` events carry
//! `{data, cursor}`, `end` carries `{cursor, exit_code, signal}`, and a mid-stream
//! read fault carries `{sentence, status}` and ends the stream — as the console
//! pump in `device/console/src/http/terminal_stream.rs` emits them today.

use super::*;

use base64::Engine as _;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;
use summrise_protocol::{
    EntryCall, EntryStreamFrame, StreamKind, ENTRY_CALL_VERSION, ENTRY_OP_STREAM_REQUEST,
};

use crate::capabilities::terminal::{PtyError, SessionId};
use crate::mcp::Arrival;

/// The tool a terminal stream performs and is audited under: the read its chunks
/// come from, named as the console's follow names it.
pub(super) const STREAM_TOOL: &str = "terminal.read";

/// The one stream route this lane produces.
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
    Opened {
        session: SessionId,
        cursor: u64,
        audit_id: u64,
    },
    /// Refuse before any chunk: send this `Kind::Res` payload.
    Refuse(Value),
}

/// Answer one stream-open frame up to (but not including) production: validate
/// the closed `entry.request.v1` shape, run the one admission, check the named
/// session and cursor can be read, and open the stream's one audit pair.
///
#[allow(clippy::too_many_arguments)] // one argument per admission fact, as answer()
pub(super) async fn answer_stream_open(
    server: &DeviceServer,
    key: &VerifyingKey,
    device_id: &str,
    peer: &str,
    frame: &Frame,
    route_enabled: bool,
    id_in_use: bool,
) -> StreamOpen {
    let request_id = frame.payload.get("id").cloned().unwrap_or(Value::Null);
    let refuse = |server: &DeviceServer, kind: &'static str, message: &'static str| {
        let server = server.clone();
        let peer = peer.to_owned();
        let request_id = request_id.clone();
        async move {
            server
                .audit_refused(STREAM_TOOL, kind, Arrival::Mesh, Some(&peer))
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
        return refuse(server, "malformed", "the stream request is malformed").await;
    };
    let call: EntryCall = match serde_json::from_value::<EntryCall>(entry_value.clone()) {
        Ok(call) if call.op == ENTRY_OP_STREAM_REQUEST => call,
        _ => return refuse(server, "malformed", "the stream request is malformed").await,
    };
    if call.validate().is_err() {
        return refuse(server, "malformed", "the stream request is malformed").await;
    }
    let body = &call.body;
    let text = |name: &str| body.get(name).and_then(Value::as_str);
    if text("route") != Some(TERMINAL_STREAM_ROUTE) {
        return refuse(
            server,
            "unsupported_route",
            "this stream route is not served over the mesh yet",
        )
        .await;
    }
    let path = text("path").unwrap_or_default().to_owned();
    let method = text("method").unwrap_or("GET").to_owned();
    // `/terminal/:device/:session/stream`: the device segment must name this
    // device (the route door already binds the route's target here; the path is
    // the caller's own claim and gets the same expected-device check S1 makes).
    let segments: Vec<&str> = path.split('/').collect();
    let (path_device, path_session) = match segments.as_slice() {
        ["", "terminal", device, session, "stream"] => (*device, *session),
        _ => {
            return refuse(server, "malformed", "the stream path is malformed").await;
        }
    };
    if path_device != device_id {
        return refuse(
            server,
            "grant_device_mismatch",
            "the stream names a different device",
        )
        .await;
    }
    let Some(session) = SessionId::parse(path_session) else {
        return refuse(server, "malformed", "the stream session id is malformed").await;
    };
    let cursor = body.get("cursor").and_then(Value::as_u64).unwrap_or(0);
    if id_in_use {
        return refuse(
            server,
            "stream_id_in_use",
            "this frame id already carries a stream",
        )
        .await;
    }

    let remote_frame: RemoteFrame = match serde_json::from_value(frame.payload.clone()) {
        Ok(frame) => frame,
        Err(error) => {
            eprintln!("summrise-device: a mesh peer sent a malformed stream frame: {error}");
            return refuse(server, "malformed", "the stream request is malformed").await;
        }
    };
    let route = route_enabled
        .then(|| frame.payload.get("route"))
        .flatten()
        .map(|value| RouteDoor {
            route: value,
            peer,
            pin: crate::node::current_pin(),
        });
    // The stream door target is the temporary Q2 default: the unary `mcp:` door.
    // A dedicated stream door changes what assertions are minted for and is the
    // operator's ruling to make (design §7 Q2).
    let target = format!("mcp:{device_id}");
    let principal = server
        .c1_verify()
        .then(|| remote::PrincipalDoor::new(&target, server.principal_replay(), Some(*key)));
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
        principal.as_ref(),
        route.as_ref(),
        Some(&remote::PeerDoor {
            peer,
            revocations: server.revocations(),
        }),
        &binding,
        STREAM_TOOL,
    ) {
        Ok(admitted) => admitted,
        Err(refusal) => {
            server
                .audit_refused(STREAM_TOOL, refusal.detail(), Arrival::Mesh, Some(peer))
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

    // The named session and cursor must be readable before the pair opens: an
    // unknown session or a dropped/ahead cursor is a pre-open refusal (a `Res`
    // error and one refused audit pair), never a stream that faults at seq 0.
    if let Err(error) = server
        .terminal_registry()
        .read_with_limit(&session, cursor, Some(0))
    {
        let kind = match &error {
            PtyError::UnknownSession { .. } => "unknown_session",
            PtyError::CursorTooOld { .. } => "cursor_too_old",
            PtyError::CursorAhead { .. } => "cursor_ahead",
            _ => "stream_refused",
        };
        return refuse(server, kind, "the terminal stream cannot be opened").await;
    }

    let args = json!({ "session": session.as_str(), "cursor": cursor }).to_string();
    let Some(audit_id) = server
        .audit_stream_open(STREAM_TOOL, Arrival::Mesh, Some(peer), Some(&args))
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
    StreamOpen::Opened {
        session,
        cursor,
        audit_id,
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
    frame_id: u64,
    session: SessionId,
    cursor: u64,
    audit_id: u64,
    send: Arc<tokio::sync::Mutex<summrise_mesh::ChannelSendHalf>>,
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
            let _ = send_stream_frame(
                &send,
                frame_id,
                terminal_frame(seq, StreamKind::Error, Some("revoked_peer")),
            )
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
                if !send_stream_frame(
                    &send,
                    frame_id,
                    chunk_frame(seq, &sse_event("fault", payload)),
                )
                .await
                {
                    outcome = (false, Some("stream_closed"));
                    break 'produce;
                }
                seq += 1;
                let _ =
                    send_stream_frame(&send, frame_id, terminal_frame(seq, StreamKind::End, None))
                        .await;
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
                let _ = send_stream_frame(
                    &send,
                    frame_id,
                    terminal_frame(seq, StreamKind::Error, Some("revoked_peer")),
                )
                .await;
                outcome = (false, Some("revoked_peer"));
                break;
            }
            let data = String::from_utf8_lossy(&answer.data).into_owned();
            let payload = json!({ "data": data, "cursor": cursor });
            if !send_stream_frame(
                &send,
                frame_id,
                chunk_frame(seq, &sse_event("output", payload)),
            )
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
            if !send_stream_frame(
                &send,
                frame_id,
                chunk_frame(seq, &sse_event("end", payload)),
            )
            .await
            {
                outcome = (false, Some("stream_closed"));
                break;
            }
            seq += 1;
            let _ = send_stream_frame(&send, frame_id, terminal_frame(seq, StreamKind::End, None))
                .await;
            break;
        }
        // Empty and alive: the parked read timed out quietly; park again.
    }
    server
        .audit_stream_close(audit_id, outcome.0, outcome.1, Arrival::Mesh, Some(&peer))
        .await;
}

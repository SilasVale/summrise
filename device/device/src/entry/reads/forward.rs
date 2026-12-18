//! The internal journal read's one hub-side path: resolve/self, presence, prepare, dial, map the
//! target's answer, and write exactly one `entry_route` ingress row per remote attempt.
//!
//! One request is at most one dial. The hub's own device is served in-process through
//! `capabilities::journal::call` and writes **zero** rows/pairs. A remote read:
//!
//! - `Offline` presence → closed 503 with zero dial/row (R1);
//! - no mesh link/trust, or a control prepare/mint refusal → closed 503/502 with zero row/dial;
//! - otherwise one dial under a one-tool child grant + one-shot route, pre-dial frame budget on the
//!   exact `summrise_mesh::Frame`, and one `entry_route` row (`journal.read`/`journal.day`/
//!   `audit.join`) whose `status`/`bytes`/`latency_ms` are the final answer's and whose `trace` is
//!   the minted frame trace the target's audit pair also carries.
//!
//! Mapping of the target's answer (`unpack_mesh_answer`):
//!
//! - `result` document → the route's exact 200 view;
//! - JSON-RPC `-32601` or an "unknown tool"/"no such tool" message → 200 view `unknown: true`,
//!   `reason: "unknown_tool"`;
//! - any other JSON-RPC error / `isError` → 200 view `unknown: true`, `reason: "refused"`;
//! - a result that is not the route's document shape → 200 view `unknown: true`,
//!   `reason: "malformed"`;
//! - target `read_too_large` (-32004 / "read_too_large") → closed 502 `read_too_large`;
//! - an unparseable answer envelope → closed 502 `bad_gateway`;
//! - dial timeout → closed 504 `device timeout` (+ row); transport failure → closed 503
//!   `device not connected` (+ row).
//!
//! `unknown` is only ever an answer the target actually gave; a transport/offline failure is a
//! closed error, never `unknown`.

use std::time::Instant;

use axum::body::Body;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{json, Map, Value};
use summrise_control::ApiError;

use super::control::{PrepareReadRefusal, PreparedRead};
use super::ReadState;
use crate::entry::audit::Ingress;
use crate::entry::door::DoorState;
use crate::entry::mcp::control::DeviceRef;
use crate::entry::mcp::forward::{
    check_frame_budget, check_issued_route_against, grant_frame_id, read_frame_payload,
};
use crate::entry::routes::RouteId;
use crate::entry::subkey::SubkeyTrust;
use crate::mesh::read::{READ_TOO_LARGE_CODE, READ_TOO_LARGE_MESSAGE};
use crate::mesh::{DialError, MeshLink};

/// What one read decided about the target's answer, before the route's own view is built.
pub(crate) enum ReadOutcome {
    /// The target answered the route's document (the capability's own JSON object).
    Doc(Value),
    /// The target answered, but not with this route's document: `unknown: true`, with this reason.
    Unanswered(&'static str),
}

/// The one read dial seam: the production adapter wraps `mesh::Dialer`; tests return canned
/// answers and record that a dial happened.
#[axum::async_trait]
pub(crate) trait ReadForwarder: Send + Sync {
    /// Verify the route as a fact, prepare the exact read frame, and dial the target once.
    ///
    /// Returns the raw `{id, result|error}` answer payload. Pre-dial refusals never return a value
    /// that would make the caller write a row; any `Ok` means an attempt started and was answered.
    #[allow(clippy::too_many_arguments)] // one argument per frame fact, as the dial seam
    async fn dial_read(
        &self,
        own_peer: &str,
        target: &DeviceRef,
        prepared: &PreparedRead,
        tool: &'static str,
        mcp: Value,
        trace: &str,
        now_ms: u64,
    ) -> Result<Value, ReadDialError>;
}

/// Why one read did not produce an answer payload, at the point it failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadDialError {
    /// Route/grant facts failed local verification before any dial: closed 502, zero row.
    PreDial,
    /// The dial refused before sending (disabled, revoked, reused route): closed 503, zero row.
    Unavailable,
    /// The request frame exceeded the mesh bound: closed 413, zero row/dial.
    TooLarge,
    /// An attempt started and the peer did not answer in time: closed 504, one row.
    Timeout,
    /// An attempt started and the channel failed: closed 503, one row.
    Transport,
    /// An attempt started and the answer was not a response frame: closed 502, one row.
    BadAnswer,
}

/// The production [`ReadForwarder`]: one mesh dialer over the hub's link, with the route key
/// derived from the entry's pinned trust (root or epoch subkey).
pub(crate) struct ProductionReadForwarder {
    dialer: tokio::sync::Mutex<crate::mesh::Dialer>,
    trust: SubkeyTrust,
}

impl ProductionReadForwarder {
    /// Build one dialer over `link`; the revocation pin is the process's shared pin for `data`.
    pub(crate) fn new(link: MeshLink, trust: SubkeyTrust, data: &std::path::Path) -> Self {
        ProductionReadForwarder {
            dialer: tokio::sync::Mutex::new(crate::mesh::Dialer::new(
                link,
                crate::revocations::shared(data),
            )),
            trust,
        }
    }
}

/// Map one dial error onto the read's closed outcomes: pre-dial refusals never write a row; a
/// timeout/transport/bad-answer attempt does.
fn map_dial_error(error: DialError) -> ReadDialError {
    match error {
        DialError::Route(_)
        | DialError::BadSignature
        | DialError::CallerMismatch
        | DialError::Expired
        | DialError::SamePeer
        | DialError::Reused
        | DialError::RevokedPeer => ReadDialError::Unavailable,
        DialError::Timeout => ReadDialError::Timeout,
        DialError::Session(_) | DialError::TargetMismatch => ReadDialError::Transport,
        DialError::UnexpectedAnswer => ReadDialError::BadAnswer,
    }
}

#[axum::async_trait]
impl ReadForwarder for ProductionReadForwarder {
    async fn dial_read(
        &self,
        own_peer: &str,
        target: &DeviceRef,
        prepared: &PreparedRead,
        tool: &'static str,
        mcp: Value,
        trace: &str,
        now_ms: u64,
    ) -> Result<Value, ReadDialError> {
        let Some(route) = prepared.route.as_ref() else {
            return Err(ReadDialError::PreDial);
        };
        check_issued_route_against(&self.trust, own_peer, target, route, now_ms)
            .map_err(|_| ReadDialError::PreDial)?;
        let key = self
            .trust
            .document_key(
                route.subkey.as_ref(),
                route.envelope.route_grant.grant_epoch,
                now_ms,
            )
            .map_err(|_| ReadDialError::PreDial)?;
        let frame_id = grant_frame_id(&mcp, 1);
        let payload = read_frame_payload(
            &mcp,
            &prepared.grant,
            prepared.grant_subkey.as_ref(),
            route,
            trace,
            frame_id,
            tool,
        )
        .map_err(|_| ReadDialError::PreDial)?;
        if check_frame_budget(&payload, frame_id).is_err() {
            return Err(ReadDialError::TooLarge);
        }
        let mut dialer = self.dialer.lock().await;
        match dialer
            .dial_entry_payload(&route.envelope, &key, frame_id, payload)
            .await
        {
            Ok(dialed) => Ok(dialed.answer),
            Err(error) => Err(map_dial_error(error)),
        }
    }
}

/// The hub's own bus path: the capability directly, no mesh frame, no audit pair, no journal row.
pub(crate) fn self_outcome(
    reads: &ReadState,
    tool: &'static str,
    arguments: Map<String, Value>,
) -> ReadOutcome {
    match crate::capabilities::journal::call(tool, arguments, reads.bus.as_deref()) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(document) => ReadOutcome::Doc(document),
            Err(_) => ReadOutcome::Unanswered("malformed"),
        },
        // A self read's arguments were validated before the call; any capability refusal is a
        // refusal, and the view stays a 200 `unknown` exactly as a remote refusal does.
        Err(_) => ReadOutcome::Unanswered("refused"),
    }
}

/// Serve one internal journal read: self in-process or one remote dial, then build the route's
/// view and (for a remote attempt) write its one ingress row.
#[allow(clippy::too_many_arguments)] // state, route, target, tool, args, clock, view builder
pub(crate) async fn serve_read<F>(
    state: &DoorState,
    reads: &ReadState,
    route: RouteId,
    target: &DeviceRef,
    tool: &'static str,
    arguments: Map<String, Value>,
    now_ms: u64,
    build: F,
) -> Response
where
    F: FnOnce(ReadOutcome) -> Response,
{
    if target.peer_id == reads.control.own_peer() {
        return build(self_outcome(reads, tool, arguments));
    }
    if !reads.control.presence(target).dials() {
        return not_connected();
    }
    let Some(forwarder) = reads.forwarder.as_ref() else {
        return unavailable_route();
    };
    let prepared = match reads.control.prepare_read(target, tool, now_ms).await {
        Ok(prepared) => prepared,
        Err(PrepareReadRefusal::Unavailable) => return unavailable_route(),
        Err(PrepareReadRefusal::BadFacts) => return bad_gateway_prepare(),
    };
    if prepared.route.is_none() {
        // The target is the hub's own device even though the peer comparison missed: serve it
        // in-process rather than dialing ourselves.
        return build(self_outcome(reads, tool, arguments));
    }
    let trace = crate::entry::mcp::forward::mint_trace();
    let mcp = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": tool, "arguments": Value::Object(arguments) },
    });
    let started = Instant::now();
    let elapsed_ms = || u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let dialed = forwarder
        .dial_read(
            reads.control.own_peer(),
            target,
            &prepared,
            tool,
            mcp,
            &trace,
            now_ms,
        )
        .await;
    let payload = match dialed {
        Ok(payload) => payload,
        Err(error) => {
            let (response, status, recorded): (Response, u16, bool) = match error {
                ReadDialError::PreDial => (bad_gateway_prepare(), 502, false),
                ReadDialError::Unavailable => (unavailable_route(), 503, false),
                ReadDialError::TooLarge => (frame_too_large(), 413, false),
                ReadDialError::Timeout => (device_timeout(), 504, true),
                ReadDialError::Transport => (not_connected(), 503, true),
                ReadDialError::BadAnswer => (bad_answer(), 502, true),
            };
            if recorded {
                record_attempt(state, route, target, &trace, status, 0, elapsed_ms()).await;
            }
            return response;
        }
    };
    match unpack_answer(payload) {
        Unpacked::TooLarge => {
            record_attempt(state, route, target, &trace, 502, 0, elapsed_ms()).await;
            read_too_large()
        }
        Unpacked::BadEnvelope => {
            record_attempt(state, route, target, &trace, 502, 0, elapsed_ms()).await;
            bad_answer()
        }
        Unpacked::Outcome(outcome) => {
            let response = build(outcome);
            let (response, status, bytes) = measure_body(response).await;
            record_attempt(state, route, target, &trace, status, bytes, elapsed_ms()).await;
            response
        }
    }
}

/// The answer one target reply carried, after the one envelope parse.
enum Unpacked {
    /// A `result` document or an answered refusal (`unknown`).
    Outcome(ReadOutcome),
    /// The target's answer was over one frame (`read_too_large`).
    TooLarge,
    /// The reply was not one `{id, result|error}` envelope.
    BadEnvelope,
}

/// Parse one target answer payload and map its error/result.
fn unpack_answer(payload: Value) -> Unpacked {
    let Ok(body) = crate::entry::mcp::wire::unpack_mesh_answer(payload) else {
        return Unpacked::BadEnvelope;
    };
    // A JSON-RPC error body: `{"jsonrpc":"2.0","id":...,"error":{"code":..,"message":..}}`.
    if body.get("jsonrpc").and_then(Value::as_str) == Some("2.0")
        && body.get("error").is_some_and(Value::is_object)
    {
        let error = &body["error"];
        let code = error.get("code").and_then(Value::as_i64);
        let message = error.get("message").and_then(Value::as_str).unwrap_or("");
        if code == Some(i64::from(READ_TOO_LARGE_CODE)) && message == READ_TOO_LARGE_MESSAGE {
            return Unpacked::TooLarge;
        }
        let lower = message.to_ascii_lowercase();
        if code == Some(-32601) || lower.contains("unknown tool") || lower.contains("no such tool")
        {
            return Unpacked::Outcome(ReadOutcome::Unanswered("unknown_tool"));
        }
        return Unpacked::Outcome(ReadOutcome::Unanswered("refused"));
    }
    // A tool-style failure carried inside a result is a refusal, never a document.
    if body.get("isError").and_then(Value::as_bool) == Some(true) {
        return Unpacked::Outcome(ReadOutcome::Unanswered("refused"));
    }
    Unpacked::Outcome(ReadOutcome::Doc(body))
}

/// Buffer one built view so the ingress row can state its exact body length; the response is
/// rebuilt byte-for-byte with its headers intact.
async fn measure_body(response: Response) -> (Response, u16, u64) {
    let status = response.status().as_u16();
    let (parts, body) = response.into_parts();
    match axum::body::to_bytes(body, 64 * 1024 * 1024).await {
        Ok(bytes) => {
            let len = bytes.len() as u64;
            (Response::from_parts(parts, Body::from(bytes)), status, len)
        }
        Err(_) => (Response::from_parts(parts, Body::empty()), status, 0),
    }
}

/// Write the one `entry_route` ingress row of a remote attempt (never for self/refusals).
async fn record_attempt(
    state: &DoorState,
    route: RouteId,
    target: &DeviceRef,
    trace: &str,
    status: u16,
    bytes: u64,
    latency_ms: u64,
) {
    crate::entry::audit::record(
        &state.audit,
        Ingress {
            request_id: trace,
            target: &target.peer_id,
            route,
            status,
            bytes,
            latency_ms,
            tool: None,
            cause: None,
            stages: None,
        },
    )
    .await;
}

/// The closed 503 when the target is known offline or a started transport attempt failed.
fn not_connected() -> Response {
    ApiError::unavailable("device not connected")
        .saying("this machine is not connected; connect it, then try again")
        .into_response()
}

/// The closed 503 for a hub that cannot prepare/dial a read route at all.
fn unavailable_route() -> Response {
    ApiError::unavailable("unavailable")
        .saying("this hub cannot reach the machine's read route right now; try again")
        .into_response()
}

/// The closed 504 when a started dial went unanswered.
fn device_timeout() -> Response {
    ApiError::gateway_timeout("device timeout")
        .saying("the device did not answer; it may still be working, so try again")
        .into_response()
}

/// The closed 502 when the hub could not verify/prepare its own route facts.
fn bad_gateway_prepare() -> Response {
    ApiError::bad_gateway("bad_gateway")
        .saying("the hub could not prepare this read's route; try again")
        .into_response()
}

/// The closed 502 when a started dial answered something unreadable.
fn bad_answer() -> Response {
    ApiError::bad_gateway("bad_gateway")
        .saying("the machine answered something this hub could not read; update the machine, then try again")
        .into_response()
}

/// The closed 502 when the target's document did not fit one mesh frame.
pub(crate) fn read_too_large() -> Response {
    ApiError::bad_gateway("read_too_large")
        .saying("the read's answer is larger than one mesh frame can carry; ask for a smaller page")
        .into_response()
}

/// The closed 413 when a read's own request frame exceeds the mesh bound (never reached a peer).
fn frame_too_large() -> Response {
    ApiError::with_status(StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large")
        .saying("the read's request does not fit one mesh frame; ask for a smaller request")
        .into_response()
}

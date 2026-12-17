//! Shared forward mechanics for all three MCP doors: trace minting, the exact-frame pre-dial
//! budget, the per-call answer wait, the one ingress row per attempt and the paired `mcp` audit
//! hook.
//!
//! The mesh dial itself lives in `mesh.rs` (C2 shared step) and is driven through a small
//! [`GrantDialer`] trait so handlers can be tested without a mesh; the production adapter wraps
//! `crate::mesh::Dialer`. The payload builders here are the exact `{id, mcp, grant|principal,
//! subkey?, route, trace}` frame the grant dial will send, so the 1 MiB budget is measured on the
//! bytes that would go on the wire, not an estimate.

use std::time::{Duration, Instant};

use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{Map, Value};

use summrise_protocol::{
    GrantEnvelope, PrincipalCredential, RouteGrantEnvelope, SubkeyCertificate,
};

use super::audit::{Caller, McpAuditRow, McpAuditSink};
use super::control::{DeviceRef, IssuedRoute, McpControl, PrepareRefusal, Prepared, TokenFacts};
use super::state::McpState;
use super::wire::unpack_mesh_answer;

/// The mesh frame bound: one request frame may not exceed 1 MiB.
pub(crate) const MAX_FRAME_BYTES: usize = summrise_mesh::frame::MAX_FRAME_BYTES;

/// The client-side budget for one MCP call over the group hop, for a non-`tools/call` request
/// (`initialize`, `tools/list`, `ping`): these answer quickly.
pub(crate) const MCP_SHORT_BUDGET: Duration = Duration::from_secs(30);
/// The client-side budget for an ordinary `tools/call` over the group hop.
pub(crate) const MCP_CALL_BUDGET: Duration = Duration::from_secs(60);
/// The client-side budget for a long-running `runs.*` call over the group hop. It outlasts the
/// 600 s run ceiling and the page's 630 s wait so a healthy run is not cut short on the hop.
pub(crate) const MCP_LONG_BUDGET: Duration = Duration::from_secs(630);
/// The margin the host keeps below the caller's budget so the answer still crosses the
/// member → host hop (and the page's own wait) before the caller's timeout fires.
const DIAL_BUDGET_MARGIN: Duration = Duration::from_secs(5);

/// Mint one 32-hex trace for a forward attempt (the join key shared by the ingress row, the
/// frame and the target audit pair).
pub(crate) fn mint_trace() -> String {
    crate::entry::auth::random_hex(16)
}

/// The client-side budget one MCP request gets on the group hop: 30 s for a non-`tools/call`
/// request, 60 s for an ordinary `tools/call`, 630 s for a `runs.*` call (the run ceiling plus
/// the page's margin). Both ends of the group hop use this one rule: the member → host client
/// (`http::group_client::mcp_budget`) and the host → target dial wait below.
pub(crate) fn call_budget(mcp: &Value) -> Duration {
    let method = mcp.get("method").and_then(Value::as_str).unwrap_or("");
    if method != "tools/call" {
        return MCP_SHORT_BUDGET;
    }
    let tool = mcp
        .get("params")
        .and_then(|params| params.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if tool.starts_with("runs.") {
        MCP_LONG_BUDGET
    } else {
        MCP_CALL_BUDGET
    }
}

/// The host → target dial answer wait for one request: the request's own [`call_budget`] less
/// [`DIAL_BUDGET_MARGIN`], so the host can still answer inside the caller's budget. A `runs.*`
/// call waits 625 s (outlasting the 600 s run ceiling), an ordinary `tools/call` 55 s, and a
/// non-`tools/call` request 25 s — never the fixed 30 s default.
pub(crate) fn dial_wait(mcp: &Value) -> Duration {
    call_budget(mcp).saturating_sub(DIAL_BUDGET_MARGIN)
}

/// The mesh frame id for a request: its numeric JSON-RPC id when it has one, else the dialer's
/// next counter (the same rule `mesh::Dialer::dial_with` uses).
pub(crate) fn grant_frame_id(mcp: &Value, next_frame: u64) -> u64 {
    mcp.get("id").and_then(Value::as_u64).unwrap_or(next_frame)
}

/// The route value on the wire: the envelope with its optional certificate as a sibling member.
fn route_value(route: &IssuedRoute) -> Result<Value, serde_json::Error> {
    let mut value = serde_json::to_value(&route.envelope)?;
    if let Some(certificate) = &route.subkey {
        if let Some(member) = value.as_object_mut() {
            member.insert("subkey".to_owned(), certificate.to_value());
        }
    }
    Ok(value)
}

/// The exact payload of a grant-authority frame for one forward attempt.
pub(crate) fn grant_frame_payload(
    mcp: &Value,
    grant: &GrantEnvelope,
    grant_subkey: Option<&SubkeyCertificate>,
    route: &IssuedRoute,
    trace: &str,
    frame_id: u64,
) -> Result<Value, serde_json::Error> {
    let mut payload = Map::new();
    payload.insert(
        "id".to_owned(),
        mcp.get("id").cloned().unwrap_or(Value::Null),
    );
    payload.insert("mcp".to_owned(), mcp.clone());
    payload.insert("grant".to_owned(), serde_json::to_value(grant)?);
    if let Some(certificate) = grant_subkey {
        payload.insert("subkey".to_owned(), certificate.to_value());
    }
    payload.insert("route".to_owned(), route_value(route)?);
    payload.insert("trace".to_owned(), Value::String(trace.to_owned()));
    let _ = frame_id;
    Ok(Value::Object(payload))
}

/// The exact payload of one S4b internal read frame: the grant-authority payload plus the
/// additive `read` sibling (`{"route": "<internal route>"}`). The target reads this raw payload
/// before its MCP dispatch, so no protocol `Frame` field and no `mcp` shape changes.
pub(crate) fn read_frame_payload(
    mcp: &Value,
    grant: &GrantEnvelope,
    grant_subkey: Option<&SubkeyCertificate>,
    route: &IssuedRoute,
    trace: &str,
    frame_id: u64,
    read_route: &str,
) -> Result<Value, serde_json::Error> {
    let mut payload = grant_frame_payload(mcp, grant, grant_subkey, route, trace, frame_id)?;
    if let Some(member) = payload.as_object_mut() {
        member.insert(
            "read".to_owned(),
            serde_json::json!({ "route": read_route }),
        );
    }
    Ok(payload)
}

/// The exact payload of a principal-authority frame for one forward attempt.
pub(crate) fn principal_frame_payload(
    mcp: &Value,
    principal: &PrincipalCredential,
    principal_subkey: Option<&SubkeyCertificate>,
    route: &IssuedRoute,
    trace: &str,
    frame_id: u64,
) -> Result<Value, serde_json::Error> {
    let mut payload = Map::new();
    payload.insert(
        "id".to_owned(),
        mcp.get("id").cloned().unwrap_or(Value::Null),
    );
    payload.insert("mcp".to_owned(), mcp.clone());
    payload.insert("principal".to_owned(), serde_json::to_value(principal)?);
    if let Some(certificate) = principal_subkey {
        payload.insert("subkey".to_owned(), certificate.to_value());
    }
    payload.insert("route".to_owned(), route_value(route)?);
    payload.insert("trace".to_owned(), Value::String(trace.to_owned()));
    let _ = frame_id;
    Ok(Value::Object(payload))
}

/// One serialized frame size over the wire cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FrameTooLarge {
    /// The size the frame would have had.
    pub bytes: usize,
}

/// Serialize the exact request frame and check it against the 1 MiB bound.
pub(crate) fn check_frame_budget(payload: &Value, frame_id: u64) -> Result<usize, FrameTooLarge> {
    let frame = summrise_mesh::Frame {
        kind: summrise_mesh::Kind::Req,
        id: frame_id,
        payload: payload.clone(),
    };
    let bytes = serde_json::to_vec(&frame)
        .map(|encoded| encoded.len())
        .unwrap_or(usize::MAX);
    if bytes > MAX_FRAME_BYTES {
        Err(FrameTooLarge { bytes })
    } else {
        Ok(bytes)
    }
}

/// The outcome of one forward attempt that reached (or failed to reach) its target.
#[derive(Debug)]
pub(crate) enum ForwardError {
    /// No route / prepare material: closed 503, no dial, no row.
    Unavailable,
    /// The exact frame exceeded 1 MiB: closed 413, no dial, no row.
    TooLarge,
    /// The dial or answer failed: one ingress row at 502, closed `unreachable`.
    Unreachable,
    /// The peer answered a shape that is not one `{id, result|error}` envelope: one ingress row at
    /// 502, closed `bad_gateway`.
    BadAnswer,
}

/// What one dial returned, as the shared forward path sees it.
#[derive(Debug)]
pub(crate) struct Dialed {
    /// The raw `{id, result|error}` payload from the peer.
    pub payload: Value,
}

/// The mesh dial seam: open one unary channel, send one grant- or principal-authority frame, and
/// return the answer.
///
/// The production adapter wraps `mesh::Dialer` (which writes no ingress row: the caller owns it).
#[axum::async_trait]
#[allow(clippy::too_many_arguments)]
pub(crate) trait GrantDialer: Send + Sync {
    /// Dial one target with a grant authority (presented or child) and the one-shot route.
    async fn dial_grant(
        &self,
        route: &RouteGrantEnvelope,
        grant: &GrantEnvelope,
        grant_subkey: Option<&SubkeyCertificate>,
        route_subkey: Option<&SubkeyCertificate>,
        mcp: Value,
        trace: &str,
        answer_timeout: Duration,
    ) -> Result<Dialed, ()>;

    /// Dial one target with the portable principal credential and the one-shot route.
    async fn dial_principal(
        &self,
        route: &RouteGrantEnvelope,
        principal: &PrincipalCredential,
        principal_subkey: Option<&SubkeyCertificate>,
        route_subkey: Option<&SubkeyCertificate>,
        mcp: Value,
        trace: &str,
        answer_timeout: Duration,
    ) -> Result<Dialed, ()>;
}

/// One forward attempt: its trace, target, route id and audit facts.
///
/// The attempt is created immediately before the dial (after every pre-dial refusal and budget
/// check). [`Attempt::finish`] writes exactly one `entry_route` row and one `mcp` audit row, so a
/// handler cannot write two ingress rows or drop the pair.
pub(crate) struct Attempt<'a> {
    /// The 32-hex trace minted for this attempt.
    pub(crate) trace: String,
    /// The resolved target (peer id for ingress, wire id for audit).
    pub(crate) target: &'a DeviceRef,
    /// The matrix route id (`mcp.aggregate`, `mcp.device`, `mcp.proxy`).
    pub(crate) route: crate::entry::routes::RouteId,
    ingress_audit: &'a crate::mcp::Audit,
    sink: &'a dyn McpAuditSink,
    caller: Option<Caller>,
    token_id: Option<&'a str>,
    tool: Option<&'a str>,
    actor: Option<&'a str>,
    started: Instant,
}

impl<'a> Attempt<'a> {
    /// Begin one forward attempt; mints a fresh trace and starts the latency clock.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn begin(
        target: &'a DeviceRef,
        route: crate::entry::routes::RouteId,
        ingress_audit: &'a crate::mcp::Audit,
        sink: &'a dyn McpAuditSink,
        caller: Option<Caller>,
        token_id: Option<&'a str>,
        tool: Option<&'a str>,
        actor: Option<&'a str>,
    ) -> Self {
        Attempt {
            trace: mint_trace(),
            target,
            route,
            ingress_audit,
            sink,
            caller,
            token_id,
            tool,
            actor,
            started: Instant::now(),
        }
    }

    /// Write the one ingress row and the paired `mcp` audit row.
    ///
    /// `bytes` is the response body length (`0` on a dial failure); `detail` is the console's
    /// bounded reason where one exists. Never fails the caller: audit loss is not a retry reason.
    pub(crate) async fn finish(self, status: u16, bytes: u64, detail: Option<&str>) {
        let latency_ms = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        crate::entry::audit::record(
            self.ingress_audit,
            crate::entry::audit::Ingress {
                request_id: &self.trace,
                target: &self.target.peer_id,
                route: self.route,
                status,
                bytes,
                latency_ms,
            },
        )
        .await;
        self.sink.record(McpAuditRow {
            kind: "mcp",
            device_id: Some(&self.target.wire_id),
            status,
            detail,
            tool: self.tool,
            token_id: self.token_id,
            caller: self.caller,
            actor: self.actor,
            trace: &self.trace,
            txn: None,
            machine_seq: None,
        });
    }
}

/// Write one S4-owned `denied` row (pre-control refusal) with a fresh non-ingress trace.
///
/// Returns the trace so a caller can log or test it. Every denied attempt gets exactly one row;
/// control-decided denials are written by control's `record_denied`, never here.
#[allow(clippy::too_many_arguments)]
pub(crate) fn record_denied(
    sink: &dyn McpAuditSink,
    device_id: Option<&str>,
    status: u16,
    detail: &str,
    tool: Option<&str>,
    token_id: Option<&str>,
    caller: Option<Caller>,
    actor: Option<&str>,
) -> String {
    let trace = mint_trace();
    sink.record(McpAuditRow {
        kind: "denied",
        device_id,
        status,
        detail: Some(detail),
        tool,
        token_id,
        caller,
        actor,
        trace: &trace,
        txn: None,
        machine_seq: None,
    });
    trace
}

/// Unwrap one mesh answer, turning a broken envelope into the closed `bad_gateway` refusal.
pub(crate) fn unwrap_answer(answer: Value) -> Result<Value, ForwardError> {
    unpack_mesh_answer(answer).map_err(|_| ForwardError::BadAnswer)
}

/// One dial attempt through the seam, returning the unwrapped JSON-RPC body.
pub(crate) async fn dial_and_unwrap(
    dialer: &dyn GrantDialer,
    route: &IssuedRoute,
    grant: &GrantEnvelope,
    grant_subkey: Option<&SubkeyCertificate>,
    mcp: Value,
    trace: &str,
    answer_timeout: Duration,
) -> Result<Value, ForwardError> {
    let dialed = dialer
        .dial_grant(
            &route.envelope,
            grant,
            grant_subkey,
            route.subkey.as_ref(),
            mcp,
            trace,
            answer_timeout,
        )
        .await
        .map_err(|_| ForwardError::Unreachable)?;
    unwrap_answer(dialed.payload)
}

/// Check one issued route as a fact before forwarding: signature/epoch/expiry against the pinned
/// trust, caller = this hub peer, and target = the peer the call resolved. No row on failure.
pub(crate) fn check_issued_route(
    state: &McpState,
    target: &DeviceRef,
    route: &IssuedRoute,
    now_ms: u64,
) -> Result<(), ForwardError> {
    let trust = state.route_trust.as_ref().ok_or(ForwardError::BadAnswer)?;
    check_issued_route_against(trust, &state.own_peer, target, route, now_ms)
}

/// [`check_issued_route`] against the explicit trust and caller peer, so S4b's J-read forwarder
/// runs the exact same route check without an [`McpState`].
pub(crate) fn check_issued_route_against(
    trust: &crate::entry::subkey::SubkeyTrust,
    own_peer: &str,
    target: &DeviceRef,
    route: &IssuedRoute,
    now_ms: u64,
) -> Result<(), ForwardError> {
    let envelope = &route.envelope;
    if !envelope.understood() {
        return Err(ForwardError::BadAnswer);
    }
    let signature_bytes = summrise_mesh::keys::hex_decode(&envelope.signature)
        .map_err(|_| ForwardError::BadAnswer)?;
    let signature = ed25519_dalek::Signature::from_slice(&signature_bytes)
        .map_err(|_| ForwardError::BadAnswer)?;
    let body = &envelope.route_grant;
    let key = trust
        .document_key(route.subkey.as_ref(), body.grant_epoch, now_ms)
        .map_err(|_| ForwardError::BadAnswer)?;
    key.verify_strict(envelope.canonical_message().as_bytes(), &signature)
        .map_err(|_| ForwardError::BadAnswer)?;
    if body.caller != own_peer || body.target == own_peer {
        return Err(ForwardError::BadAnswer);
    }
    if now_ms >= body.expires_at_ms {
        return Err(ForwardError::BadAnswer);
    }
    if body.target != target.peer_id {
        return Err(ForwardError::BadAnswer);
    }
    Ok(())
}

/// Record a verified route as a directory holder fact, as the S1 entry did.
pub(crate) fn record_directory(state: &McpState, route: &IssuedRoute) {
    let Some(directory) = &state.directory else {
        return;
    };
    let grant = &route.envelope.route_grant;
    if let Ok(registration) = summrise_protocol::directory::DirectoryRegistration::new(
        &grant.workspace,
        &grant.target,
        grant.service.name.clone(),
        &grant.target,
        grant.grant_epoch,
    ) {
        directory.insert(registration);
    }
}

/// Map a prepare refusal to its closed wire answer.
pub(crate) fn prepare_refusal_response(refusal: PrepareRefusal) -> Response {
    match refusal {
        PrepareRefusal::Unavailable => {
            super::wire::WireError::unavailable("unavailable").into_response()
        }
        PrepareRefusal::BadFacts => super::wire::WireError::bad_gateway().into_response(),
    }
}

/// Prepare the child grant and route for one token-door call, check the route as a fact, and
/// record its directory fact. A refusal writes no ingress row and dials nothing.
#[allow(clippy::result_large_err)] // the closed error answer is the wire Response every door returns
pub(crate) async fn prepare_target(
    state: &McpState,
    control: &dyn McpControl,
    facts: &TokenFacts,
    target: &DeviceRef,
    now_ms: u64,
) -> Result<Prepared, Response> {
    let prepared = control
        .prepare(facts, target, now_ms)
        .await
        .map_err(prepare_refusal_response)?;
    if let Some(route) = prepared.route.as_ref() {
        check_issued_route(state, &prepared.target, route, now_ms)
            .map_err(|_| super::wire::WireError::bad_gateway().into_response())?;
        record_directory(state, route);
    }
    Ok(prepared)
}

/// Issue the one route for a grant-bearing or principal call (no second grant). `Ok(None)` is the
/// hub's own device, which needs no route.
#[allow(clippy::result_large_err)] // the closed error answer is the wire Response every door returns
pub(crate) async fn issue_route_for_target(
    state: &McpState,
    control: &dyn McpControl,
    target: &DeviceRef,
    now_ms: u64,
) -> Result<Option<IssuedRoute>, Response> {
    if target.peer_id == state.own_peer.as_ref() {
        return Ok(None);
    }
    let route = control
        .issue_route_for_browser(target, now_ms)
        .await
        .map_err(prepare_refusal_response)?;
    check_issued_route(state, target, &route, now_ms)
        .map_err(|_| super::wire::WireError::bad_gateway().into_response())?;
    record_directory(state, &route);
    Ok(Some(route))
}

/// One grant-authority forward attempt, as a handler hands it to the shared path.
pub(crate) struct GrantCall<'a> {
    /// The resolved target.
    pub target: &'a DeviceRef,
    /// The matrix id (`mcp.aggregate` / `mcp.device` / `mcp.proxy`).
    pub route_id: crate::entry::routes::RouteId,
    /// The authority grant (child grant for token doors, presented grant for the grant-bearer path).
    pub grant: &'a GrantEnvelope,
    /// The grant's epoch-subkey certificate, when a subkey signed it.
    pub grant_subkey: Option<&'a SubkeyCertificate>,
    /// The one-shot route, or `None` for the hub's own device.
    pub route: Option<&'a IssuedRoute>,
    /// The request to forward unchanged.
    pub mcp: Value,
    /// The audit caller.
    pub caller: Caller,
    /// The token record id, when a token authorized the call.
    pub token_id: Option<&'a str>,
    /// The `tools/call` tool name, when the request names one.
    pub tool: Option<&'a str>,
    /// Who acted beyond the coarse caller (`group:<wire>` / `gateway:<wire>`), when known.
    pub actor: Option<&'a str>,
}

/// One principal-authority forward attempt (`/mcp` proxy).
pub(crate) struct PrincipalCall<'a> {
    /// The resolved target.
    pub target: &'a DeviceRef,
    /// The matrix id (`mcp.proxy`).
    pub route_id: crate::entry::routes::RouteId,
    /// The page's portable principal credential.
    pub principal: &'a PrincipalCredential,
    /// The credential's epoch-subkey certificate, when one rode beside it.
    pub principal_subkey: Option<&'a SubkeyCertificate>,
    /// The one-shot route, or `None` for the hub's own device.
    pub route: Option<&'a IssuedRoute>,
    /// The request to forward.
    pub mcp: Value,
    /// The audit caller (`Console` for `/mcp`).
    pub caller: Caller,
    /// The token record id, when one authorized the call.
    pub token_id: Option<&'a str>,
    /// The `tools/call` tool name, when the request names one.
    pub tool: Option<&'a str>,
}

/// The closed wire answer for a forward failure.
fn failure_response(error: ForwardError) -> Response {
    match error {
        ForwardError::Unavailable => {
            super::wire::WireError::unavailable("unavailable").into_response()
        }
        ForwardError::TooLarge => super::wire::WireError::payload_too_large().into_response(),
        ForwardError::Unreachable => super::wire::WireError::unreachable().into_response(),
        ForwardError::BadAnswer => super::wire::WireError::bad_gateway().into_response(),
    }
}

/// The byte length of a JSON body the caller receives (for the ingress `bytes` field).
fn json_len(body: &Value) -> u64 {
    serde_json::to_vec(body)
        .map(|bytes| u64::try_from(bytes.len()).unwrap_or(0))
        .unwrap_or(0)
}

/// Forward one grant-admitted call through the one shared path: self execution or route + budget +
/// dial, one ingress row, one `mcp` row, one unwrap, closed refusals.
///
/// `shape` runs on the unwrapped target body before the one audit pair is written, so a
/// `tools/list` shaping failure (unknown capability group, >1024 tools) is recorded with the
/// final response status/length. `Err((status, body))` is the closed non-2xx JSON answer.
pub(crate) async fn forward_grant_with<F>(
    state: &McpState,
    call: GrantCall<'_>,
    shape: F,
) -> Response
where
    F: FnOnce(Value) -> Result<Value, (axum::http::StatusCode, Value)>,
{
    let is_self = call.target.peer_id == state.own_peer.as_ref();
    if is_self {
        let Some(executor) = state.self_device.as_ref() else {
            return failure_response(ForwardError::Unavailable);
        };
        let attempt = Attempt::begin(
            call.target,
            call.route_id,
            &state.ingress,
            state.sink.as_ref(),
            Some(call.caller),
            call.token_id,
            call.tool,
            call.actor,
        );
        let trace = attempt.trace.clone();
        match executor
            .execute_grant(call.mcp, call.grant, call.grant_subkey, &trace)
            .await
        {
            Ok(body) => match shape(body) {
                Ok(body) => {
                    let bytes = json_len(&body);
                    attempt.finish(200, bytes, None).await;
                    (axum::http::StatusCode::OK, Json(body)).into_response()
                }
                Err((status, body)) => {
                    let bytes = json_len(&body);
                    attempt.finish(status.as_u16(), bytes, None).await;
                    (status, Json(body)).into_response()
                }
            },
            Err(error) => {
                attempt.finish(502, 0, None).await;
                failure_response(error)
            }
        }
    } else {
        let Some(route) = call.route else {
            return failure_response(ForwardError::Unavailable);
        };
        let Some(dialer) = state.dialer.as_deref() else {
            return failure_response(ForwardError::Unavailable);
        };
        let attempt = Attempt::begin(
            call.target,
            call.route_id,
            &state.ingress,
            state.sink.as_ref(),
            Some(call.caller),
            call.token_id,
            call.tool,
            call.actor,
        );
        let trace = attempt.trace.clone();
        let frame_id = grant_frame_id(&call.mcp, 0);
        let payload = match grant_frame_payload(
            &call.mcp,
            call.grant,
            call.grant_subkey,
            route,
            &trace,
            frame_id,
        ) {
            Ok(payload) => payload,
            Err(_) => {
                attempt.finish(502, 0, None).await;
                return failure_response(ForwardError::BadAnswer);
            }
        };
        if check_frame_budget(&payload, frame_id).is_err() {
            // No ingress row, no dial: the frame was refused before the attempt started.
            drop(attempt);
            return failure_response(ForwardError::TooLarge);
        }
        let answer_timeout = dial_wait(&call.mcp);
        match dial_and_unwrap(
            dialer,
            route,
            call.grant,
            call.grant_subkey,
            call.mcp,
            &trace,
            answer_timeout,
        )
        .await
        {
            Ok(body) => match shape(body) {
                Ok(body) => {
                    let bytes = json_len(&body);
                    attempt.finish(200, bytes, None).await;
                    (axum::http::StatusCode::OK, Json(body)).into_response()
                }
                Err((status, body)) => {
                    let bytes = json_len(&body);
                    attempt.finish(status.as_u16(), bytes, None).await;
                    (status, Json(body)).into_response()
                }
            },
            Err(error) => {
                attempt.finish(502, 0, None).await;
                failure_response(error)
            }
        }
    }
}

/// The unshaped forward: the response body is the unwrapped target answer unchanged.
pub(crate) async fn forward_grant(state: &McpState, call: GrantCall<'_>) -> Response {
    forward_grant_with(state, call, Ok).await
}

/// Forward one principal-admitted call (`/mcp`): the same shared path with a principal authority.
pub(crate) async fn forward_principal(state: &McpState, call: PrincipalCall<'_>) -> Response {
    let is_self = call.target.peer_id == state.own_peer.as_ref();
    if is_self {
        let Some(executor) = state.self_device.as_ref() else {
            return failure_response(ForwardError::Unavailable);
        };
        let attempt = Attempt::begin(
            call.target,
            call.route_id,
            &state.ingress,
            state.sink.as_ref(),
            Some(call.caller),
            call.token_id,
            call.tool,
            None,
        );
        let trace = attempt.trace.clone();
        match executor
            .execute_principal(call.mcp, call.principal, call.principal_subkey, &trace)
            .await
        {
            Ok(body) => {
                let bytes = json_len(&body);
                attempt.finish(200, bytes, None).await;
                (axum::http::StatusCode::OK, Json(body)).into_response()
            }
            Err(error) => {
                attempt.finish(502, 0, None).await;
                failure_response(error)
            }
        }
    } else {
        let Some(route) = call.route else {
            return failure_response(ForwardError::Unavailable);
        };
        let Some(dialer) = state.dialer.as_deref() else {
            return failure_response(ForwardError::Unavailable);
        };
        let attempt = Attempt::begin(
            call.target,
            call.route_id,
            &state.ingress,
            state.sink.as_ref(),
            Some(call.caller),
            call.token_id,
            call.tool,
            None,
        );
        let trace = attempt.trace.clone();
        let frame_id = grant_frame_id(&call.mcp, 0);
        let payload = match principal_frame_payload(
            &call.mcp,
            call.principal,
            call.principal_subkey,
            route,
            &trace,
            frame_id,
        ) {
            Ok(payload) => payload,
            Err(_) => {
                attempt.finish(502, 0, None).await;
                return failure_response(ForwardError::BadAnswer);
            }
        };
        if check_frame_budget(&payload, frame_id).is_err() {
            drop(attempt);
            return failure_response(ForwardError::TooLarge);
        }
        let answer_timeout = dial_wait(&call.mcp);
        let dialed = dialer
            .dial_principal(
                &route.envelope,
                call.principal,
                call.principal_subkey,
                route.subkey.as_ref(),
                call.mcp,
                &trace,
                answer_timeout,
            )
            .await;
        match dialed {
            Ok(dialed) => match unwrap_answer(dialed.payload) {
                Ok(body) => {
                    let bytes = json_len(&body);
                    attempt.finish(200, bytes, None).await;
                    (axum::http::StatusCode::OK, Json(body)).into_response()
                }
                Err(error) => {
                    attempt.finish(502, 0, None).await;
                    failure_response(error)
                }
            },
            Err(()) => {
                attempt.finish(502, 0, None).await;
                failure_response(ForwardError::Unreachable)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::audit::tests::RecordedAudit;
    use super::super::wire::unpack_mesh_answer;
    use super::*;
    use crate::test_support::TempDir;
    use axum::http::Method;
    use serde_json::json;
    use summrise_core::grant::Grant;
    use summrise_protocol::{
        GrantEnvelope, RouteGrantEnvelope, RouteGrantV1, ServiceName, ServiceRef,
        SubkeyCertificate, UriScheme,
    };

    fn grant() -> GrantEnvelope {
        GrantEnvelope {
            grant: Grant {
                device_id: "bb".repeat(32),
                tools: vec!["terminal.list".to_owned()],
                expires_at_ms: 9_999,
                allow_destructive: false,
                nonce: "cc".repeat(16),
                grant_epoch: 3,
            },
            signature: "dd".repeat(64),
        }
    }

    fn certificate() -> SubkeyCertificate {
        SubkeyCertificate {
            epoch: 3,
            public_key: "ee".repeat(32),
            issued_at_ms: 100,
            signature: "ff".repeat(64),
        }
    }

    fn route() -> IssuedRoute {
        IssuedRoute {
            envelope: RouteGrantEnvelope {
                route_grant: RouteGrantV1 {
                    v: 1,
                    id: "0123456789abcdef".to_owned(),
                    workspace: "22".repeat(16),
                    caller: "11".repeat(32),
                    target: "bb".repeat(32),
                    service: ServiceRef::new(
                        UriScheme::Mcp,
                        ServiceName::parse("runs.exec").expect("a service name"),
                    ),
                    grant_epoch: 3,
                    issued_at_ms: 1,
                    expires_at_ms: 9_999,
                    candidates: vec![],
                },
                signature: "33".repeat(64),
            },
            subkey: None,
        }
    }

    fn mcp() -> Value {
        json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"terminal.list","arguments":{}}})
    }

    fn route_id() -> crate::entry::routes::RouteId {
        crate::entry::routes::classify(&Method::POST, "/mcp/all")
            .expect("mcp.all is a matrix row")
            .id
    }

    #[test]
    fn trace_is_exactly_32_lowercase_hex_and_fresh_each_time() {
        let one = mint_trace();
        let two = mint_trace();
        assert_eq!(one.len(), 32);
        assert!(one
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        assert_ne!(one, two);
    }

    #[test]
    fn the_grant_frame_is_the_exact_wire_shape_with_the_trace() {
        let grant = grant();
        let route = route();
        let payload = grant_frame_payload(&mcp(), &grant, None, &route, &mint_trace(), 7).unwrap();
        assert_eq!(payload["id"], 7);
        assert_eq!(payload["mcp"]["method"], "tools/call");
        assert_eq!(payload["grant"]["grant"]["device_id"], "bb".repeat(32));
        assert!(payload.get("principal").is_none());
        assert!(payload.get("subkey").is_none());
        assert_eq!(payload["route"]["route_grant"]["target"], "bb".repeat(32));
        assert_eq!(payload["trace"].as_str().unwrap().len(), 32);
        let mut keys: Vec<&str> = payload
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, vec!["grant", "id", "mcp", "route", "trace"]);
    }

    #[test]
    fn both_certificates_ride_in_their_two_distinct_slots() {
        let cert = certificate();
        let mut route = route();
        route.subkey = Some(cert.clone());
        let payload =
            grant_frame_payload(&mcp(), &grant(), Some(&cert), &route, &mint_trace(), 7).unwrap();
        assert_eq!(payload["subkey"]["epoch"], 3);
        assert_eq!(payload["route"]["subkey"]["epoch"], 3);
        assert!(payload["route"]["route_grant"].get("subkey").is_none());
    }

    #[test]
    fn the_principal_frame_carries_principal_not_grant() {
        let credential = PrincipalCredential::from_value(&json!({
            "assertion": {
                "assertion": {
                    "v": 1,
                    "workspace": "22".repeat(16),
                    "principal": "00".repeat(16),
                    "role": "operator",
                    "grant_epoch": 3,
                    "issued_at_ms": 1,
                    "expires_at_ms": 9_999,
                    "audience": "workspace",
                    "policy": "open",
                    "holder": "44".repeat(32),
                    "allow_destructive": false,
                    "nonce": "55".repeat(16)
                },
                "signature": "66".repeat(64)
            },
            "proof": {
                "proof": {
                    "v": 1,
                    "assertion_hash": "77".repeat(32),
                    "nonce": "88".repeat(16),
                    "issued_at_ms": 2,
                    "target": "page:0123456789abcdef0123456789abcdef",
                    "request_hash": "99".repeat(32)
                },
                "signature": "aa".repeat(64)
            }
        }))
        .expect("a valid credential shape");
        let payload = principal_frame_payload(
            &mcp(),
            &credential,
            Some(&certificate()),
            &route(),
            &mint_trace(),
            7,
        )
        .unwrap();
        assert!(payload.get("grant").is_none());
        assert!(payload["principal"]["assertion"].is_object());
        assert_eq!(payload["subkey"]["epoch"], 3);
        assert_eq!(payload["route"]["route_grant"]["v"], 1);
    }

    #[test]
    fn frame_id_prefers_the_numeric_jsonrpc_id_and_falls_back_to_the_counter() {
        assert_eq!(grant_frame_id(&mcp(), 0), 7);
        assert_eq!(grant_frame_id(&json!({"id":"abc"}), 0), 0);
        assert_eq!(grant_frame_id(&json!({"id":"abc"}), 41), 41);
        assert_eq!(grant_frame_id(&json!({}), 2), 2);
    }

    #[test]
    fn the_budget_is_measured_on_the_serialized_frame_against_one_mebibyte() {
        let mut small = mcp();
        small["params"]["arguments"]["pad"] = json!("x".repeat(1024));
        let frame_id = grant_frame_id(&small, 0);
        let payload =
            grant_frame_payload(&small, &grant(), None, &route(), &mint_trace(), frame_id).unwrap();
        let bytes = check_frame_budget(&payload, frame_id).unwrap();
        let frame = summrise_mesh::Frame {
            kind: summrise_mesh::Kind::Req,
            id: frame_id,
            payload,
        };
        assert_eq!(bytes, serde_json::to_vec(&frame).unwrap().len());
        assert!(bytes < MAX_FRAME_BYTES);
    }

    #[test]
    fn an_oversized_payload_reports_frame_too_large_at_the_exact_boundary() {
        let mut large = mcp();
        // A payload whose serialized frame is over the 1 MiB cap.
        large["params"]["arguments"]["pad"] = json!("x".repeat(MAX_FRAME_BYTES));
        let frame_id = grant_frame_id(&large, 0);
        let payload =
            grant_frame_payload(&large, &grant(), None, &route(), &mint_trace(), frame_id).unwrap();
        let error = check_frame_budget(&payload, frame_id).unwrap_err();
        assert!(error.bytes > MAX_FRAME_BYTES);
        assert_eq!(MAX_FRAME_BYTES, 1024 * 1024);
    }

    #[test]
    fn the_call_budget_and_dial_wait_match_the_tool_ceiling() {
        let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
        let state = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "state.get", "arguments": {} }
        });
        let run = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "runs.exec", "arguments": {} }
        });
        assert_eq!(call_budget(&list), Duration::from_secs(30));
        assert_eq!(call_budget(&state), Duration::from_secs(60));
        assert_eq!(call_budget(&run), Duration::from_secs(630));
        assert_eq!(dial_wait(&list), Duration::from_secs(25));
        assert_eq!(dial_wait(&state), Duration::from_secs(55));
        assert_eq!(dial_wait(&run), Duration::from_secs(625));
        assert!(
            dial_wait(&run) > Duration::from_secs(600),
            "the host → target wait outlasts the 600 s run ceiling"
        );
        assert!(
            dial_wait(&run) < call_budget(&run),
            "the host still answers inside the member's 630 s budget"
        );
        assert!(
            dial_wait(&state) >= Duration::from_secs(55),
            "an ordinary tools/call is not cut at the old 30 s cap"
        );
    }

    #[tokio::test]
    async fn the_forward_path_hands_the_dialer_the_per_call_answer_wait() {
        use crate::entry::mcp::tests::{device_facts, Env};

        let env = Env::new();
        for (tool, expected) in [
            ("state.get", Duration::from_secs(55)),
            ("runs.exec", Duration::from_secs(625)),
        ] {
            let request = json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": tool, "arguments": {} }
            });
            let facts = device_facts("tok", &env.target, &[tool]);
            let grant = env.control.grant_for(&env.target, &facts, env.now);
            let route = env.control.route_for(&env.target, env.now);
            let call = GrantCall {
                target: &env.target,
                route_id: route_id(),
                grant: &grant,
                grant_subkey: None,
                route: Some(&route),
                mcp: request,
                caller: Caller::Client,
                token_id: None,
                tool: Some(tool),
                actor: None,
            };
            let response = forward_grant_with(&env.state, call, Ok).await;
            assert_eq!(response.status(), axum::http::StatusCode::OK, "{tool}");
            let calls = env.dialer.calls();
            let last = calls
                .last()
                .unwrap_or_else(|| panic!("{tool}: the dial ran"));
            assert_eq!(last.timeout, expected, "{tool}");
            assert!(
                last.timeout > Duration::from_secs(30),
                "{tool}: a slow target answer is not cut at the old 30 s default"
            );
        }
    }

    #[tokio::test]
    async fn one_finish_writes_one_ingress_row_and_one_mcp_row_sharing_the_trace() {
        let dir = TempDir::new("s4-forward-attempt");
        let audit = crate::mcp::Audit::new(dir.as_ref());
        let sink = RecordedAudit::new();
        let target = DeviceRef {
            wire_id: "aa".repeat(32),
            name: Some("Alpha".to_owned()),
            peer_id: "bb".repeat(32),
        };
        let attempt = Attempt::begin(
            &target,
            route_id(),
            &audit,
            &sink,
            Some(Caller::Client),
            Some("tok-1"),
            Some("terminal.list"),
            None,
        );
        let trace = attempt.trace.clone();
        assert_eq!(trace.len(), 32);
        attempt.finish(200, 512, None).await;

        let events = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
        let rows: Vec<Value> = events
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(rows.len(), 1, "exactly one ingress row: {rows:?}");
        assert_eq!(rows[0]["kind"], "entry_route");
        assert_eq!(rows[0]["trace"], trace);
        assert_eq!(
            rows[0]["target"],
            "bb".repeat(32),
            "ingress names the peer id"
        );
        assert_eq!(rows[0]["route"], "mcp.aggregate");
        assert_eq!(rows[0]["status"], 200);
        assert_eq!(rows[0]["bytes"], 512);
        assert!(rows[0]["latency_ms"].is_u64());

        assert_eq!(sink.count(), 1);
        let row = &sink.rows()[0];
        assert_eq!(row["kind"], "mcp");
        assert_eq!(row["device_id"], "aa".repeat(32), "audit names the wire id");
        assert_eq!(row["trace"], trace);
        assert_eq!(row["status"], 200);
        assert_eq!(row["tool"], "terminal.list");
        assert_eq!(row["token_id"], "tok-1");
        assert_eq!(row["caller"], "client");
    }

    #[tokio::test]
    async fn a_dial_failure_finish_records_zero_bytes_and_no_mcp_success() {
        let dir = TempDir::new("s4-forward-failure");
        let audit = crate::mcp::Audit::new(dir.as_ref());
        let sink = RecordedAudit::new();
        let target = DeviceRef {
            wire_id: "aa".repeat(32),
            name: None,
            peer_id: "bb".repeat(32),
        };
        let attempt = Attempt::begin(
            &target,
            route_id(),
            &audit,
            &sink,
            Some(Caller::Console),
            None,
            None,
            None,
        );
        let trace = attempt.trace.clone();
        attempt.finish(502, 0, None).await;
        let events = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
        let row: Value = serde_json::from_str(events.lines().next().unwrap()).unwrap();
        assert_eq!(row["status"], 502);
        assert_eq!(row["bytes"], 0);
        assert_eq!(row["trace"], trace);
        assert_eq!(sink.count(), 1);
        assert_eq!(sink.rows()[0]["status"], 502);
    }

    #[test]
    fn record_denied_writes_one_denied_row_with_a_fresh_trace_and_no_ingress() {
        let sink = RecordedAudit::new();
        let trace = record_denied(
            &sink,
            Some("aa"),
            403,
            "unknown",
            Some("terminal.list"),
            None,
            Some(Caller::Console),
            None,
        );
        assert_eq!(trace.len(), 32);
        assert_eq!(sink.count(), 1);
        let row = &sink.rows()[0];
        assert_eq!(row["kind"], "denied");
        assert_eq!(row["status"], 403);
        assert_eq!(row["detail"], "unknown");
        assert_eq!(row["trace"], trace);
        assert_eq!(row["caller"], "console");
    }

    #[test]
    fn unwrap_turns_a_broken_peer_answer_into_bad_answer() {
        let good = json!({"id": 1, "result": {"jsonrpc":"2.0","id":1,"result":{}}});
        assert_eq!(
            unwrap_answer(good).unwrap(),
            json!({"jsonrpc":"2.0","id":1,"result":{}})
        );
        assert!(matches!(
            unwrap_answer(json!({"id": 1})),
            Err(ForwardError::BadAnswer)
        ));
        assert!(matches!(
            unwrap_answer(json!([])),
            Err(ForwardError::BadAnswer)
        ));
        assert!(matches!(
            unpack_mesh_answer(json!({"id":1,"result":{},"error":{}})),
            Err(super::super::wire::UnpackError::NotEnvelope)
        ));
    }
}

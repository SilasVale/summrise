//! `POST /mcp/all`: the fleet-token aggregate door.
//!
//! Order: hub gate → 415/406 → bearer shape (no control call) → token lookup (401 family, control
//! denial on every T row) → 8 MiB body → JSON-RPC envelope → local `initialize`/`ping`/202/-32601,
//! or a forwarded `tools/list`/`tools/call` through the shared grant forward path.
//!
//! The door never authorizes a tool: the token becomes a short-lived child grant, and the target's
//! one admission runs. `out_of_scope` and `revoked` are byte-identical to `unknown` on the wire;
//! only control's denial detail tells them apart.
//!
//! Every request-level failure of `tools/list` and `tools/call` is an MCP answer at HTTP 200:
//! a JSON-RPC error (target resolution, `tools/list`, `initialize`), or an `isError` tool result
//! naming the machine, whether a tool could have run, and the next action (`tools/call` backend
//! failure). Common MCP clients, including DSH 0.3.0, turn a non-2xx status into a protocol or
//! transport failure (`CLIENT_HTTP_NOT_IMPLEMENTED`) and hide the body; auth, transport and
//! malformed-envelope statuses (401/403, 413/415/406, 400 parse/invalid) stay HTTP. The forward
//! path writes the target/ingress audit rows with the transport outcome before the answer is
//! reshaped, so Activity still distinguishes an offline machine from a tool that ran and failed.

use std::time::Instant;

use axum::body::{to_bytes, Body, Bytes};
use axum::http::{Method, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::entry::audit::{record_stages, McpStageRow, McpStageTimings, MCP_STAGE_KIND};

use super::audit::Caller;
use super::control::McpControl;
use super::credentials::{
    aggregate_token_unauthorized, aggregate_wrong_door, bearer_from_headers, bearer_problem,
    bearer_unauthorized, grant_on_aggregate, token_door, BearerKind,
};
use super::forward::{
    forward_grant_with_stages, mint_trace, prepare_target, GatewayPreStages, GrantCall,
};
use super::present::{
    add_device_argument, add_tool_aliases, aggregate_initialize_result, filter_tools_by_groups,
    filter_tools_for, scope_within_cap, take_tool_groups, target_tools_within_cap,
};
use super::resolve::{
    aggregate_call_device, aggregate_service_uri, control_denial_detail, resolve_for_wire,
    service_uri_refusal, take_aggregate_device, wrong_door_refusal,
};
use super::state::McpState;
use super::wire::{
    accept_allows_json, content_type_is_json, jsonrpc_error, jsonrpc_error_body, jsonrpc_result,
    method_not_found, validate_request, WireError, MAX_BODY_BYTES, RETRY_AFTER_MS,
};

/// The one aggregate door name refusals name.
const DOOR: &str = "/mcp/all";

/// The aggregate matrix row id.
fn aggregate_route() -> crate::entry::routes::RouteId {
    crate::entry::routes::classify(&Method::POST, DOOR)
        .expect("mcp.aggregate is a matrix row")
        .id
}

/// The JSON-RPC server-error code for a call the aggregate door could not carry out. The closed
/// wire code stays in `data.code`, so a client or log reader can still tell offline from broken.
const GATEWAY_ERROR_CODE: i64 = -32000;

/// The largest closed error body the door reads back to reshape it.
const MAX_FAILURE_BODY_BYTES: usize = 64 * 1024;

/// The closed gateway failure read from a non-2xx forward answer.
struct WireFailure {
    code: String,
    retryable: bool,
    retry_after_ms: u64,
    /// The trace the forward path carried, when the closed body names one.
    trace: Option<String>,
    /// The closed failure cause, when the body names one.
    cause: Option<String>,
    /// Whether the target may have executed the tool, when the body names one.
    may_have_run: Option<bool>,
}

impl WireFailure {
    fn from_answer(status: StatusCode, body: &Value) -> Self {
        let code = body
            .get("error")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                body.get("error")
                    .and_then(|error| error.get("data"))
                    .and_then(|data| data.get("code"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| default_failure_code(status).to_owned());
        let retry_after_ms = body
            .get("retry_after_ms")
            .and_then(Value::as_u64)
            .unwrap_or(RETRY_AFTER_MS);
        let retryable = !matches!(
            code.as_str(),
            "payload_too_large" | "bad_request" | "forbidden" | "not_found"
        );
        Self {
            code,
            retryable,
            retry_after_ms,
            trace: body.get("trace").and_then(Value::as_str).map(str::to_owned),
            cause: body.get("cause").and_then(Value::as_str).map(str::to_owned),
            may_have_run: body.get("may_have_run").and_then(Value::as_bool),
        }
    }
}

fn default_failure_code(status: StatusCode) -> &'static str {
    match status {
        StatusCode::PAYLOAD_TOO_LARGE => "payload_too_large",
        StatusCode::BAD_GATEWAY => "bad_gateway",
        StatusCode::GATEWAY_TIMEOUT => "timeout",
        _ => "unavailable",
    }
}

/// A sentence an MCP client can act on: what was attempted, whether a tool could have run, and
/// what to do next. A bare HTTP 5xx is rendered by the DSH client as
/// `CLIENT_HTTP_NOT_IMPLEMENTED`, which hides all three.
fn backend_failure_text(failure: &WireFailure, tool: Option<&str>, target: &str) -> String {
    let call = match tool {
        Some(tool) => format!("{tool} on {target}"),
        None => format!("tools/list from {target}"),
    };
    match failure.code.as_str() {
        "unavailable" => format!(
            "{call} did not run: the gateway has no route to that machine right now (it may be \
             offline or restarting). No tool ran. Retry in about 1 second."
        ),
        "timeout" if tool.is_some() => format!(
            "{call} did not answer before its mesh deadline; the tool may still be running (the \
             target stops it at its own budget and kills a run's process group). Check {target}'s \
             Activity before retrying."
        ),
        "timeout" => {
            format!("{call} did not answer before its mesh deadline; retry in about 1 second.")
        }
        "cancelled" if tool.is_some() => format!(
            "{call} was cancelled before it answered. The tool may have run; check {target}'s \
             Activity before retrying."
        ),
        "cancelled" => format!("{call} was cancelled before it answered; retry in about 1 second."),
        "unreachable" if tool.is_some() => format!(
            "{call} did not complete: the mesh dial failed or the machine did not answer in time. \
             The tool may or may not have run; check {target}'s Activity before retrying."
        ),
        "unreachable" => format!(
            "{call} did not complete: the mesh dial failed or the machine did not answer in time. \
             Retry in about 1 second."
        ),
        "bad_gateway" if tool.is_some() => format!(
            "{call} got an answer the gateway could not trust, so nothing can be concluded from \
             this call. The tool may have run. Retry; if it repeats, check {target}'s version."
        ),
        "bad_gateway" => format!(
            "{call} got an answer the gateway could not trust, so nothing can be concluded from \
             this call. Retry; if it repeats, check {target}'s version."
        ),
        "payload_too_large" => format!(
            "{call} is too large for one mesh frame (1 MiB); nothing was sent. Shorten the \
             payload and retry."
        ),
        other => {
            format!("{call} failed before reaching the machine ({other}). Retry in about 1 second.")
        }
    }
}

/// Reshape a non-2xx forward answer into an MCP answer.
///
/// A refusal that already speaks JSON-RPC keeps its code, message and data; only its status moves
/// to 200, because MCP clients report a non-2xx status as a transport failure and hide the refusal.
/// A closed gateway failure becomes an `isError` tool result for `tools/call` or a JSON-RPC error
/// for `tools/list`. The forward path has already written the target/ingress audit rows with the
/// transport outcome, so Activity still shows the 502/503/504; only the client-facing shape changes.
async fn shape_backend_answer(
    response: Response,
    id: &Value,
    tool: Option<&str>,
    target: &super::control::DeviceRef,
    pre_dial_trace: Option<&str>,
) -> Response {
    if response.status().is_success() {
        return response;
    }
    let status = response.status();
    let body = match to_bytes(response.into_body(), MAX_FAILURE_BODY_BYTES).await {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null),
        Err(_) => Value::Null,
    };
    if body.get("jsonrpc").is_some() && body.get("error").is_some() {
        // A refusal already names its id, code and data; keep the body byte-for-byte and only
        // move the status to 200 so the client surfaces it.
        return (StatusCode::OK, Json(body)).into_response();
    }
    let failure = WireFailure::from_answer(status, &body);
    let target_name = target
        .name
        .clone()
        .unwrap_or_else(|| target.wire_id.clone());
    let text = backend_failure_text(&failure, tool, &target_name);
    let pre_dial = pre_dial_trace.is_some();
    let code = failure.code.clone();
    let mut structured = json!({
        "code": code,
        "target": target.wire_id,
        "retryable": failure.retryable,
        "retry_after_ms": failure.retry_after_ms,
    });
    if let Some(trace) = failure.trace.as_deref().or(pre_dial_trace) {
        structured["trace"] = json!(trace);
    }
    // A refusal that failed before the dial never reached the target: name the cause and say
    // plainly that no tool ran. Forward-path failures bring their own cause/may_have_run from the
    // closed body (e.g. a timeout with may_have_run: true).
    if let Some(cause) = failure
        .cause
        .as_deref()
        .or_else(|| pre_dial.then_some(failure.code.as_str()))
    {
        structured["cause"] = json!(cause);
    }
    if let Some(may_have_run) = failure.may_have_run.or_else(|| pre_dial.then_some(false)) {
        structured["may_have_run"] = json!(may_have_run);
    }
    if tool.is_some() {
        let result = json!({
            "content": [{ "type": "text", "text": text }],
            "isError": true,
            "structuredContent": structured,
        });
        return (StatusCode::OK, Json(jsonrpc_result(id.clone(), result))).into_response();
    }
    jsonrpc_error(
        StatusCode::OK,
        id.clone(),
        GATEWAY_ERROR_CODE,
        &text,
        Some(structured),
    )
}

/// Write one gateway `mcp_stage` row for a call that failed before the forward attempt started
/// (target resolution, grant/route preparation): the trace, cause and the phases measured so far.
#[allow(clippy::too_many_arguments)]
async fn record_gateway_refusal(
    state: &McpState,
    trace: &str,
    target: Option<&super::control::DeviceRef>,
    tool: Option<&str>,
    status: u16,
    cause: &str,
    total_ms: u64,
    stages: McpStageTimings,
) {
    record_stages(
        &state.ingress,
        &McpStageRow {
            ts_ms: crate::http::now_ms(),
            kind: MCP_STAGE_KIND,
            side: "gateway",
            trace,
            target: target.map(|target| target.peer_id.as_str()),
            tool,
            status,
            cause: Some(cause),
            may_have_run: Some(false),
            total_ms,
            admission_ms: None,
            execute_ms: None,
            encode_ms: None,
            auth_ms: stages.auth_ms,
            lookup_ms: stages.lookup_ms,
            prepare_ms: stages.prepare_ms,
        },
    )
    .await;
}

/// Handle one `POST /mcp/all` request.
pub(crate) async fn handle(state: &McpState, request: Request<Body>) -> Response {
    handle_as(state, request, None).await
}

/// [`handle`] with the acting peer recorded as the audit row's `actor` (`gateway:<wire>` when a
/// member's local gateway forwards an AI call). A direct host door passes `None`.
pub(crate) async fn handle_as(
    state: &McpState,
    request: Request<Body>,
    actor: Option<&str>,
) -> Response {
    let control = match state.gate() {
        Ok(control) => control.clone(),
        Err(response) => return response,
    };
    let headers = request.headers().clone();
    if !content_type_is_json(&headers) {
        return WireError::unsupported_media_type().into_response();
    }
    if !accept_allows_json(&headers) {
        return WireError::not_acceptable().into_response();
    }

    // Shape gate: no control call, no body read, no row for S1–S4.
    let secret = match bearer_from_headers(&headers) {
        Some(BearerKind::Token(secret)) => secret,
        Some(BearerKind::Grant(_)) => {
            return grant_on_aggregate(DOOR).into_response();
        }
        None => {
            let problem = bearer_problem(&headers);
            return bearer_unauthorized(DOOR, problem, "a fleet token (srm_…)").into_response();
        }
    };

    let now = state.now_ms();
    let auth_started = Instant::now();
    let facts = match control.authenticate_token(&secret, now) {
        Ok(facts) => facts,
        Err(refusal) => {
            let trace = mint_trace();
            control.record_denied(&trace, None, refusal.detail()).await;
            return aggregate_token_unauthorized(DOOR, refusal).into_response();
        }
    };
    if !control.opens_aggregate(&facts) {
        let trace = mint_trace();
        control
            .record_denied(&trace, Some(&facts.id), "not_an_aggregate_token")
            .await;
        return aggregate_wrong_door(DOOR, &token_door(&facts)).into_response();
    }
    control.record_used(&facts.id, now);
    let auth_ms = elapsed_ms(auth_started);
    // Optional AI-client attribution headers (display only, never authorization). Malformed or
    // absent values are ignored; the gateway stamps the accepted hint into the forwarded request
    // so the target records it, and strips any client-supplied copy first.
    let client = crate::mcp::ClientHint::from_headers(&headers);

    let body = match axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(_) => return WireError::payload_too_large().into_response(),
    };
    let envelope = match validate_request(&body) {
        Ok(envelope) => envelope,
        Err(response) => return response,
    };
    let Some(id) = envelope.id.clone() else {
        return super::wire::accepted();
    };
    match envelope.method.as_str() {
        "initialize" => initialize(state, control.as_ref(), &facts, id),
        "ping" => (StatusCode::OK, Json(jsonrpc_result(id, json!({})))).into_response(),
        "tools/list" => {
            tools_list(
                state,
                control.as_ref(),
                &facts,
                id,
                body,
                actor,
                auth_ms,
                &client,
            )
            .await
        }
        "tools/call" => {
            tools_call(
                state,
                control.as_ref(),
                &facts,
                id,
                body,
                now,
                actor,
                auth_ms,
                &client,
            )
            .await
        }
        _ => method_not_found(id),
    }
}

/// Milliseconds as `u64` (saturating).
fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Local `initialize`: the token's registered scope, capped and never truncated.
fn initialize(
    state: &McpState,
    control: &dyn McpControl,
    facts: &super::control::TokenFacts,
    id: Value,
) -> Response {
    let devices = control.scoped_devices(facts, state.now_ms());
    if !scope_within_cap(&devices) {
        return jsonrpc_error(
            StatusCode::OK,
            id,
            GATEWAY_ERROR_CODE,
            "this token reaches more devices than the aggregate door can describe (cap 64); \
             narrow the token's device scope",
            Some(json!({"code": "bad_gateway", "retryable": false})),
        );
    }
    (
        StatusCode::OK,
        Json(jsonrpc_result(
            id,
            aggregate_initialize_result(&devices, state.version()),
        )),
    )
        .into_response()
}

/// Forward `tools/list`: choose the first online target in scope, prepare, forward, shape.
async fn tools_list(
    state: &McpState,
    control: &dyn McpControl,
    facts: &super::control::TokenFacts,
    id: Value,
    body: Bytes,
    actor: Option<&str>,
    auth_ms: u64,
    client: &crate::mcp::ClientHint,
) -> Response {
    let lookup_started = Instant::now();
    let scope = control.scoped_devices(facts, state.now_ms());
    if !scope_within_cap(&scope) {
        return jsonrpc_error(
            StatusCode::OK,
            id,
            GATEWAY_ERROR_CODE,
            "this token reaches more devices than the aggregate door can describe (cap 64); \
             narrow the token's device scope",
            Some(json!({"code": "bad_gateway", "retryable": false})),
        );
    }
    let Some(target) = control.online_target(facts, state.now_ms()) else {
        return jsonrpc_error(
            StatusCode::OK,
            id,
            GATEWAY_ERROR_CODE,
            "no machine in this token's fleet is connected; connect one of them, then try again",
            Some(json!({
                "code": "devices not connected",
                "retryable": true,
                "retry_after_ms": RETRY_AFTER_MS,
            })),
        );
    };
    let lookup_ms = elapsed_ms(lookup_started);
    let mut mcp: Value = match serde_json::from_slice(&body) {
        Ok(mcp) => mcp,
        Err(_) => return super::wire::parse_error(),
    };
    client.stamp(&mut mcp);
    let groups = match take_tool_groups(&mut mcp) {
        Ok(groups) => groups,
        Err(message) => return jsonrpc_error(StatusCode::OK, id, -32602, &message, None),
    };
    let prepare_started = Instant::now();
    let prepared = match prepare_target(state, control, facts, &target, state.now_ms()).await {
        Ok(prepared) => prepared,
        Err(response) => {
            let status = response.status().as_u16();
            let cause = match response.status() {
                StatusCode::SERVICE_UNAVAILABLE => "unavailable",
                _ => "bad_gateway",
            };
            let trace = mint_trace();
            record_gateway_refusal(
                state,
                &trace,
                Some(&target),
                None,
                status,
                cause,
                auth_ms
                    .saturating_add(lookup_ms)
                    .saturating_add(elapsed_ms(prepare_started)),
                McpStageTimings {
                    auth_ms: Some(auth_ms),
                    lookup_ms: Some(lookup_ms),
                    prepare_ms: Some(elapsed_ms(prepare_started)),
                    ..Default::default()
                },
            )
            .await;
            return shape_backend_answer(response, &id, None, &target, Some(&trace)).await;
        }
    };
    let prepare_ms = elapsed_ms(prepare_started);
    let allowed = facts.tools.clone();
    let workspace = facts.workspace_hex.clone();
    let shape_id = id.clone();
    let shape = move |body: Value| -> Result<Value, (StatusCode, Value)> {
        if !target_tools_within_cap(&body) {
            return Err((StatusCode::BAD_GATEWAY, json!({"error":"bad_gateway"})));
        }
        if body.get("error").is_some() {
            // A target JSON-RPC error passes through as 200, unshaped.
            return Ok(body);
        }
        let mut body = body;
        if let Some(groups) = groups.as_deref() {
            if let Err(message) = filter_tools_by_groups(&mut body, groups) {
                return Ok(jsonrpc_error_body(shape_id, -32602, &message));
            }
        }
        filter_tools_for(&mut body, &allowed, &workspace);
        add_device_argument(&mut body, &scope);
        add_tool_aliases(&mut body);
        Ok(body)
    };
    let call = GrantCall {
        target: &prepared.target,
        route_id: aggregate_route(),
        grant: &prepared.grant,
        grant_subkey: prepared.grant_subkey.as_ref(),
        route: prepared.route.as_ref(),
        mcp,
        caller: Caller::Client,
        token_id: Some(&facts.id),
        tool: None,
        actor,
    };
    let answer = forward_grant_with_stages(
        state,
        call,
        shape,
        Some(GatewayPreStages {
            auth_ms,
            lookup_ms,
            prepare_ms,
        }),
    )
    .await;
    shape_backend_answer(answer, &id, None, &prepared.target, None).await
}

/// Forward `tools/call`: resolve the device argument, shape aliases, prepare, forward.
#[allow(clippy::too_many_arguments)] // state, control, facts, id, body, now, actor, auth timing are distinct inputs
async fn tools_call(
    state: &McpState,
    control: &dyn McpControl,
    facts: &super::control::TokenFacts,
    id: Value,
    body: Bytes,
    now: u64,
    actor: Option<&str>,
    auth_ms: u64,
    client: &crate::mcp::ClientHint,
) -> Response {
    let mut mcp: Value = match serde_json::from_slice(&body) {
        Ok(mcp) => mcp,
        Err(_) => return super::wire::parse_error(),
    };
    let lookup_started = Instant::now();
    let taken = take_aggregate_device(&mut mcp);
    let scope = control.scoped_devices(facts, now);
    let requested = match aggregate_call_device(taken, &scope) {
        Ok(requested) => requested,
        Err(message) => {
            super::forward::record_denied(
                state.sink.as_ref(),
                None,
                400,
                "missing_device",
                None,
                Some(&facts.id),
                Some(Caller::Client),
                actor,
            );
            return jsonrpc_error(StatusCode::OK, id, -32602, &message, None);
        }
    };
    let service_uri = match aggregate_service_uri(&requested) {
        Ok(uri) => uri,
        Err(error) => {
            super::forward::record_denied(
                state.sink.as_ref(),
                Some(&requested),
                400,
                "service_uri",
                None,
                Some(&facts.id),
                Some(Caller::Client),
                actor,
            );
            return service_uri_refusal(&requested, None, &error.to_string()).into_mcp_response(id);
        }
    };
    if let Some(uri) = &service_uri {
        if super::resolve::wrong_door_uri(uri) {
            super::forward::record_denied(
                state.sink.as_ref(),
                Some(&requested),
                400,
                "wrong_door",
                None,
                Some(&facts.id),
                Some(Caller::Client),
                actor,
            );
            return wrong_door_refusal(&requested, uri).into_mcp_response(id);
        }
    }
    let resolution = control.resolve(facts, &requested, now);
    let target = match resolve_for_wire(&requested, service_uri.as_ref(), resolution.clone()) {
        Ok(target) => target,
        Err(refusal) => {
            let detail = control_denial_detail(&resolution);
            let trace = mint_trace();
            control.record_denied(&trace, Some(&facts.id), detail).await;
            let tool = crate::remote::requested_tool(&mcp).map(str::to_owned);
            record_gateway_refusal(
                state,
                &trace,
                None,
                tool.as_deref(),
                403,
                "unknown_device",
                auth_ms.saturating_add(elapsed_ms(lookup_started)),
                McpStageTimings {
                    auth_ms: Some(auth_ms),
                    lookup_ms: Some(elapsed_ms(lookup_started)),
                    ..Default::default()
                },
            )
            .await;
            return refusal.into_mcp_response(id);
        }
    };
    let lookup_ms = elapsed_ms(lookup_started);
    // Alias rewrite is shaping, not authorization: exact names are never rewritten.
    super::present::resolve_tool_alias(&mut mcp, &facts.tools);
    // Stamp the gateway-captured client attribution after stripping any client-supplied copy.
    client.stamp(&mut mcp);
    let tool = crate::remote::requested_tool(&mcp).map(str::to_owned);
    let prepare_started = Instant::now();
    let prepared = match prepare_target(state, control, facts, &target, now).await {
        Ok(prepared) => prepared,
        Err(response) => {
            let status = response.status().as_u16();
            let cause = match response.status() {
                StatusCode::SERVICE_UNAVAILABLE => "unavailable",
                _ => "bad_gateway",
            };
            let prepare_ms = elapsed_ms(prepare_started);
            let trace = mint_trace();
            record_gateway_refusal(
                state,
                &trace,
                Some(&target),
                tool.as_deref(),
                status,
                cause,
                auth_ms.saturating_add(lookup_ms).saturating_add(prepare_ms),
                McpStageTimings {
                    auth_ms: Some(auth_ms),
                    lookup_ms: Some(lookup_ms),
                    prepare_ms: Some(prepare_ms),
                    ..Default::default()
                },
            )
            .await;
            return shape_backend_answer(response, &id, tool.as_deref(), &target, Some(&trace))
                .await;
        }
    };
    let prepare_ms = elapsed_ms(prepare_started);
    let call = GrantCall {
        target: &prepared.target,
        route_id: aggregate_route(),
        grant: &prepared.grant,
        grant_subkey: prepared.grant_subkey.as_ref(),
        route: prepared.route.as_ref(),
        mcp,
        caller: Caller::Client,
        token_id: Some(&facts.id),
        tool: tool.as_deref(),
        actor,
    };
    let answer = forward_grant_with_stages(
        state,
        call,
        Ok,
        Some(GatewayPreStages {
            auth_ms,
            lookup_ms,
            prepare_ms,
        }),
    )
    .await;
    shape_backend_answer(answer, &id, tool.as_deref(), &prepared.target, None).await
}

//! `POST /mcp/all`: the fleet-token aggregate door.
//!
//! Order: hub gate → 415/406 → bearer shape (no control call) → token lookup (401 family, control
//! denial on every T row) → 8 MiB body → JSON-RPC envelope → local `initialize`/`ping`/202/-32601,
//! or a forwarded `tools/list`/`tools/call` through the shared grant forward path.
//!
//! The door never authorizes a tool: the token becomes a short-lived child grant, and the target's
//! one admission runs. `out_of_scope` and `revoked` are byte-identical to `unknown` on the wire;
//! only control's denial detail tells them apart.

use axum::body::{Body, Bytes};
use axum::http::{Method, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use super::audit::Caller;
use super::control::McpControl;
use super::credentials::{
    aggregate_token_unauthorized, aggregate_wrong_door, bearer_from_headers, bearer_problem,
    bearer_unauthorized, grant_on_aggregate, token_door, BearerKind,
};
use super::forward::{forward_grant_with, mint_trace, prepare_target, GrantCall};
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
        "tools/list" => tools_list(state, control.as_ref(), &facts, id, body, actor).await,
        "tools/call" => tools_call(state, control.as_ref(), &facts, id, body, now, actor).await,
        _ => method_not_found(id),
    }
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
        return WireError::bad_gateway().into_response();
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
) -> Response {
    let scope = control.scoped_devices(facts, state.now_ms());
    if !scope_within_cap(&scope) {
        return WireError::bad_gateway().into_response();
    }
    let Some(target) = control.online_target(facts, state.now_ms()) else {
        return WireError::unavailable("devices not connected")
            .saying("no machine in this token's fleet is connected; connect one of them, then try again")
            .retrying(RETRY_AFTER_MS)
            .into_response();
    };
    let mut mcp: Value = match serde_json::from_slice(&body) {
        Ok(mcp) => mcp,
        Err(_) => return super::wire::parse_error(),
    };
    let groups = match take_tool_groups(&mut mcp) {
        Ok(groups) => groups,
        Err(message) => return jsonrpc_error(StatusCode::OK, id, -32602, &message, None),
    };
    let prepared = match prepare_target(state, control, facts, &target, state.now_ms()).await {
        Ok(prepared) => prepared,
        Err(response) => return response,
    };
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
    forward_grant_with(state, call, shape).await
}

/// Forward `tools/call`: resolve the device argument, shape aliases, prepare, forward.
async fn tools_call(
    state: &McpState,
    control: &dyn McpControl,
    facts: &super::control::TokenFacts,
    id: Value,
    body: Bytes,
    now: u64,
    actor: Option<&str>,
) -> Response {
    let mut mcp: Value = match serde_json::from_slice(&body) {
        Ok(mcp) => mcp,
        Err(_) => return super::wire::parse_error(),
    };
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
            return jsonrpc_error(StatusCode::BAD_REQUEST, id, -32602, &message, None);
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
            return service_uri_refusal(&requested, None, &error.to_string()).into_response(id);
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
            return wrong_door_refusal(&requested, uri).into_response(id);
        }
    }
    let resolution = control.resolve(facts, &requested, now);
    let target = match resolve_for_wire(&requested, service_uri.as_ref(), resolution.clone()) {
        Ok(target) => target,
        Err(refusal) => {
            let detail = control_denial_detail(&resolution);
            let trace = mint_trace();
            control.record_denied(&trace, Some(&facts.id), detail).await;
            return refusal.into_response(id);
        }
    };
    // Alias rewrite is shaping, not authorization: exact names are never rewritten.
    super::present::resolve_tool_alias(&mut mcp, &facts.tools);
    let tool = crate::remote::requested_tool(&mcp).map(str::to_owned);
    let prepared = match prepare_target(state, control, facts, &target, now).await {
        Ok(prepared) => prepared,
        Err(response) => return response,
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
        tool: tool.as_deref(),
        actor,
    };
    super::forward::forward_grant(state, call).await
}

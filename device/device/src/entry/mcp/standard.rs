//! `POST /mcp/:device`: the device door.
//!
//! Three authorities in one handler, in this order: both present → `400 multiple_authorities`;
//! a bearer takes the standard token/grant path (415/406 → shape 401 → lookup/verify → registry/
//! policy → 8 MiB body → local envelope answers or forward); a principal header alone keeps the
//! S1 compatibility path (no 415/406, no local answers, closed `403 unknown`/`403 unauthorized`,
//! `502 unreachable`, target body at 200) and forwards the presented credential unchanged.
//!
//! `tools/list` forwards to the path device and filters by the credential's tools + workspace
//! binding (no device argument, no aliases); `tools/call` forwards a short-lived child grant
//! (token path), the presented grant (grant path) or the principal (principal path) through the
//! one shared forward/self path. The target's one admission still authorizes.

use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use super::audit::Caller;
use super::control::{McpControl, WireRefusal};
use super::credentials::{
    bearer_from_headers, bearer_problem, bearer_unauthorized, bearer_value, device_door,
    device_token_mismatch, device_token_unauthorized, device_wrong_endpoint, token_door,
    BearerKind,
};
use super::forward::{
    forward_grant, forward_grant_with, forward_principal, mint_trace, prepare_target,
    record_denied, GrantCall, PrincipalCall,
};
use super::present::{
    filter_tools_for, initialize_result, resolve_tool_alias, target_tools_within_cap,
};
use super::principal_gate::verify_principal_at_entry;
use super::resolve::{unknown_device_wire, workspace_policy_wire};
use super::state::McpState;
use super::wire::{
    accept_allows_json, content_type_is_json, jsonrpc_result, method_not_found, validate_request,
    WireError, MAX_BODY_BYTES,
};
use crate::entry::browser::{call_id, principal, requested_service};
use crate::principal::RequestBinding;

/// The principal credential header name (S1).
const PRINCIPAL_CREDENTIAL_HEADER: &str = "x-summrise-principal-credential";

/// The `mcp.device` matrix row id.
fn device_route() -> crate::entry::routes::RouteId {
    crate::entry::routes::classify(&Method::POST, "/mcp/x")
        .expect("mcp.device is a matrix row")
        .id
}

/// Handle one `POST /mcp/:device` request; `device_id` is the path's wire id.
pub(crate) async fn handle(state: &McpState, device_id: &str, request: Request<Body>) -> Response {
    let control = match state.gate() {
        Ok(control) => control.clone(),
        Err(response) => return response,
    };
    if !plain_segment(device_id) {
        return WireError::bad_request("malformed").into_response();
    }
    let headers = request.headers().clone();
    let has_principal = headers.contains_key(PRINCIPAL_CREDENTIAL_HEADER);
    let has_bearer = bearer_value(&headers).is_some();
    if has_principal && has_bearer {
        return WireError::bad_request("multiple_authorities").into_response();
    }
    if has_principal {
        return handle_principal(state, control.as_ref(), device_id, &headers, request).await;
    }
    handle_bearer(state, control.as_ref(), device_id, &headers, request).await
}

/// The standard bearer path: 415/406 first, then token or grant.
async fn handle_bearer(
    state: &McpState,
    control: &dyn McpControl,
    device_id: &str,
    headers: &HeaderMap,
    request: Request<Body>,
) -> Response {
    if !content_type_is_json(headers) {
        return WireError::unsupported_media_type().into_response();
    }
    if !accept_allows_json(headers) {
        return WireError::not_acceptable().into_response();
    }
    let door = device_door(device_id);
    match bearer_from_headers(headers) {
        Some(BearerKind::Token(secret)) => {
            handle_token(state, control, device_id, &door, &secret, request).await
        }
        Some(BearerKind::Grant(_)) => {
            let raw = bearer_value(headers).unwrap_or_default().to_owned();
            handle_grant(state, control, device_id, &door, &raw, request).await
        }
        None => bearer_unauthorized(&door, bearer_problem(headers), "the device token (srm_…)")
            .into_response(),
    }
}

/// Read the 8 MiB bounded body; `None` means the closed 413 response.
#[allow(clippy::result_large_err)] // the closed error answer is the wire Response every door returns
async fn read_body(request: Request<Body>) -> Result<Bytes, Response> {
    axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES)
        .await
        .map_err(|_| WireError::payload_too_large().into_response())
}

/// The local JSON-RPC answers both bearer paths share: `initialize`, `ping`, unknown method.
fn local_answer(state: &McpState, device_id: &str, method: &str, id: Value) -> Option<Response> {
    match method {
        "initialize" => Some(
            (
                StatusCode::OK,
                Json(jsonrpc_result(
                    id,
                    initialize_result(device_id, state.version()),
                )),
            )
                .into_response(),
        ),
        "ping" => Some((StatusCode::OK, Json(jsonrpc_result(id, json!({})))).into_response()),
        _ => None,
    }
}

/// The token branch: `srm_…` device token on its own device.
async fn handle_token(
    state: &McpState,
    control: &dyn McpControl,
    device_id: &str,
    door: &str,
    secret: &str,
    request: Request<Body>,
) -> Response {
    let now = state.now_ms();
    let facts = match control.authenticate_token(secret, now) {
        Ok(facts) => facts,
        Err(refusal) => {
            let trace = mint_trace();
            control.record_denied(&trace, None, refusal.detail()).await;
            return device_token_unauthorized(door, refusal).into_response();
        }
    };
    if control.opens_aggregate(&facts) || !control.opens_device(&facts) {
        let trace = mint_trace();
        control
            .record_denied(&trace, Some(&facts.id), "api_token_wrong_endpoint")
            .await;
        return device_wrong_endpoint(door).into_response();
    }
    if facts.device_id != device_id {
        let trace = mint_trace();
        control
            .record_denied(&trace, Some(&facts.id), "api_token_device_mismatch")
            .await;
        return device_token_mismatch(door, &token_door(&facts)).into_response();
    }
    control.record_used(&facts.id, now);

    let target = match control.resolve_wire_device(device_id, now) {
        Ok(target) => target,
        Err(WireRefusal::Unknown) => {
            let trace = mint_trace();
            control
                .record_denied(&trace, Some(&facts.id), "unknown_device")
                .await;
            return unknown_device_wire(device_id).into_response();
        }
        Err(WireRefusal::PolicyDenied) => {
            let trace = mint_trace();
            control
                .record_denied(&trace, Some(&facts.id), "workspace_policy_denied")
                .await;
            return workspace_policy_wire().into_response();
        }
    };

    let body = match read_body(request).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let envelope = match validate_request(&body) {
        Ok(envelope) => envelope,
        Err(response) => return response,
    };
    let Some(id) = envelope.id.clone() else {
        return super::wire::accepted();
    };
    if let Some(response) = local_answer(state, device_id, &envelope.method, id.clone()) {
        return response;
    }
    let mcp: Value = match serde_json::from_slice(&body) {
        Ok(mcp) => mcp,
        Err(_) => return super::wire::parse_error(),
    };
    match envelope.method.as_str() {
        "tools/list" => {
            let prepared = match prepare_target(state, control, &facts, &target, now).await {
                Ok(prepared) => prepared,
                Err(response) => return response,
            };
            let allowed = facts.tools.clone();
            let workspace = facts.workspace_hex.clone();
            let shape = move |body: Value| -> Result<Value, (StatusCode, Value)> {
                if !target_tools_within_cap(&body) {
                    return Err((StatusCode::BAD_GATEWAY, json!({"error":"bad_gateway"})));
                }
                if body.get("error").is_some() {
                    return Ok(body);
                }
                let mut body = body;
                filter_tools_for(&mut body, &allowed, &workspace);
                Ok(body)
            };
            let call = GrantCall {
                target: &prepared.target,
                route_id: device_route(),
                grant: &prepared.grant,
                grant_subkey: prepared.grant_subkey.as_ref(),
                route: prepared.route.as_ref(),
                mcp,
                caller: Caller::Client,
                token_id: Some(&facts.id),
                tool: None,
                actor: None,
            };
            forward_grant_with(state, call, shape).await
        }
        "tools/call" => {
            let mut mcp = mcp;
            resolve_tool_alias(&mut mcp, &facts.tools);
            let tool = crate::remote::requested_tool(&mcp).map(str::to_owned);
            let prepared = match prepare_target(state, control, &facts, &target, now).await {
                Ok(prepared) => prepared,
                Err(response) => return response,
            };
            let call = GrantCall {
                target: &prepared.target,
                route_id: device_route(),
                grant: &prepared.grant,
                grant_subkey: prepared.grant_subkey.as_ref(),
                route: prepared.route.as_ref(),
                mcp,
                caller: Caller::Client,
                token_id: Some(&facts.id),
                tool: tool.as_deref(),
                actor: None,
            };
            forward_grant(state, call).await
        }
        _ => method_not_found(id),
    }
}

/// The grant-bearer branch: verify locally, forward the presented grant unchanged, no child grant.
async fn handle_grant(
    state: &McpState,
    control: &dyn McpControl,
    device_id: &str,
    door: &str,
    raw_bearer: &str,
    request: Request<Body>,
) -> Response {
    let _ = door;
    let now = state.now_ms();
    let (grant, cert) = match control.verify_grant_bearer(raw_bearer, device_id, now) {
        Ok(verified) => verified,
        Err(refusal) => {
            record_denied(
                state.sink.as_ref(),
                Some(device_id),
                403,
                refusal.code(),
                None,
                None,
                Some(Caller::Client),
                None,
            );
            return WireError::forbidden(refusal.code()).into_response();
        }
    };
    let target = match control.resolve_wire_device(device_id, now) {
        Ok(target) => target,
        Err(WireRefusal::Unknown) => {
            let trace = mint_trace();
            control.record_denied(&trace, None, "unknown_device").await;
            return unknown_device_wire(device_id).into_response();
        }
        Err(WireRefusal::PolicyDenied) => {
            let trace = mint_trace();
            control
                .record_denied(&trace, None, "workspace_policy_denied")
                .await;
            return workspace_policy_wire().into_response();
        }
    };

    let body = match read_body(request).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let envelope = match validate_request(&body) {
        Ok(envelope) => envelope,
        Err(response) => return response,
    };
    let Some(id) = envelope.id.clone() else {
        return super::wire::accepted();
    };
    if let Some(response) = local_answer(state, device_id, &envelope.method, id.clone()) {
        return response;
    }
    let mcp: Value = match serde_json::from_slice(&body) {
        Ok(mcp) => mcp,
        Err(_) => return super::wire::parse_error(),
    };
    let route = match super::forward::issue_route_for_target(state, control, &target, now).await {
        Ok(route) => route,
        Err(response) => return response,
    };
    match envelope.method.as_str() {
        "tools/list" => {
            let allowed = grant.grant.tools.clone();
            let workspace = state.workspace_hex.to_string();
            let shape = move |body: Value| -> Result<Value, (StatusCode, Value)> {
                if !target_tools_within_cap(&body) {
                    return Err((StatusCode::BAD_GATEWAY, json!({"error":"bad_gateway"})));
                }
                if body.get("error").is_some() {
                    return Ok(body);
                }
                let mut body = body;
                filter_tools_for(&mut body, &allowed, &workspace);
                Ok(body)
            };
            let call = GrantCall {
                target: &target,
                route_id: device_route(),
                grant: &grant,
                grant_subkey: cert.as_ref(),
                route: route.as_ref(),
                mcp,
                caller: Caller::Client,
                token_id: None,
                tool: None,
                actor: None,
            };
            forward_grant_with(state, call, shape).await
        }
        "tools/call" => {
            let mut mcp = mcp;
            resolve_tool_alias(&mut mcp, &grant.grant.tools);
            let tool = crate::remote::requested_tool(&mcp).map(str::to_owned);
            let call = GrantCall {
                target: &target,
                route_id: device_route(),
                grant: &grant,
                grant_subkey: cert.as_ref(),
                route: route.as_ref(),
                mcp,
                caller: Caller::Client,
                token_id: None,
                tool: tool.as_deref(),
                actor: None,
            };
            forward_grant(state, call).await
        }
        _ => method_not_found(id),
    }
}

/// S1 principal compatibility: principal header only, raw JSON-RPC body, no local answers.
async fn handle_principal(
    state: &McpState,
    control: &dyn McpControl,
    device_id: &str,
    headers: &HeaderMap,
    request: Request<Body>,
) -> Response {
    let (credential, certificate) = match principal(headers) {
        Ok(parsed) => parsed,
        Err((code, status)) => {
            return (status, Json(json!({"error": code}))).into_response();
        }
    };
    let body = match read_body(request).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let mcp: Value = match serde_json::from_slice(&body) {
        Ok(mcp) => mcp,
        Err(_) => {
            return (StatusCode::BAD_REQUEST, Json(json!({"error":"malformed"}))).into_response()
        }
    };
    if call_id(&mcp).is_none() || requested_service(&mcp).is_none() {
        return (StatusCode::BAD_REQUEST, Json(json!({"error":"malformed"}))).into_response();
    }
    let now = state.now_ms();
    let target = match control.resolve_wire_device(device_id, now) {
        Ok(target) => target,
        Err(_) => return (StatusCode::FORBIDDEN, Json(json!({"error":"unknown"}))).into_response(),
    };
    let binding = RequestBinding::Mcp(&mcp);
    if let Err(refusal) = verify_principal_at_entry(
        state,
        &credential,
        certificate.as_ref(),
        &binding,
        &target.peer_id,
        now,
    ) {
        return refusal.into_response();
    }
    let route = match super::forward::issue_route_for_target(state, control, &target, now).await {
        Ok(route) => route,
        Err(response) => return response,
    };
    let tool = crate::remote::requested_tool(&mcp).map(str::to_owned);
    let call = PrincipalCall {
        target: &target,
        route_id: device_route(),
        principal: &credential,
        principal_subkey: certificate.as_ref(),
        route: route.as_ref(),
        mcp,
        caller: Caller::Console,
        token_id: None,
        tool: tool.as_deref(),
    };
    forward_principal(state, call).await
}

/// Whether one path segment is a plain segment (the matrix path rule already ran).
fn plain_segment(segment: &str) -> bool {
    !segment.is_empty() && !segment.contains('/') && !segment.chars().any(char::is_control)
}

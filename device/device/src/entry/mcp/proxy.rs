//! `POST /mcp`: the operator/principal proxy.
//!
//! Principal header only (a bearer, cookie or session beside it is not an authority and is
//! ignored); body `{device_id, request, grant?, poll?}`. A portable principal is verified at the
//! entry for `mcp:<peer>` against the inner request (`Mcp`) and forwarded unchanged. An O18
//! page-door credential (proof target `page:<32 hex>`, `PageApi` binding over the exact wrapper)
//! is verified by the page door and bridged to a short-lived target-bound child credential before
//! entering the same shared principal/self seam. No local answers, ever: `initialize`, `ping`,
//! notifications and unknown methods all reach the target, and `poll` is accepted and ignored.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use super::audit::Caller;
use super::control::WireRefusal;
use super::forward::{forward_principal, issue_route_for_target, PrincipalCall};
use super::page_bridge::{bridge_page_credential, is_page_credential, BridgedCredential};
use super::principal_gate::verify_principal_at_entry;
use super::state::McpState;
use super::wire::{WireError, MAX_BODY_BYTES};
use crate::entry::browser::{call_id, principal, requested_service};
use crate::principal::RequestBinding;

/// The `mcp.proxy` matrix row id.
fn proxy_route() -> crate::entry::routes::RouteId {
    crate::entry::routes::classify(&Method::POST, "/mcp")
        .expect("mcp.proxy is a matrix row")
        .id
}

/// The closed S1 `{"error": code}` answer used for every `/mcp` parse/authority refusal.
fn closed_error(code: &'static str, status: StatusCode) -> Response {
    (status, Json(json!({"error": code}))).into_response()
}

/// What the wrapper carries once it has passed shape checks.
struct ProxyBody {
    wrapper: Value,
    device_id: String,
    request: Value,
}

/// Parse and validate the proxy wrapper. `Err` is the already-built closed `400` answer.
#[allow(clippy::result_large_err)] // the closed error answer is the wire Response every door returns
fn parse_wrapper(body: &[u8]) -> Result<ProxyBody, Response> {
    let wrapper: Value = serde_json::from_slice(body)
        .map_err(|_| closed_error("malformed", StatusCode::BAD_REQUEST))?;
    let Some(object) = wrapper.as_object() else {
        return Err(closed_error("malformed", StatusCode::BAD_REQUEST));
    };
    // S1's closed answer for a legacy grant: presence is the refusal, even an empty one.
    if object.contains_key("grant") {
        return Err(closed_error(
            "unsupported_authority",
            StatusCode::BAD_REQUEST,
        ));
    }
    let device_id = match object.get("device_id").and_then(Value::as_str) {
        Some(id) if !id.is_empty() => id.to_owned(),
        _ => return Err(closed_error("malformed", StatusCode::BAD_REQUEST)),
    };
    let Some(request) = object
        .get("request")
        .filter(|value| value.is_object())
        .cloned()
    else {
        return Err(closed_error("malformed", StatusCode::BAD_REQUEST));
    };
    if call_id(&request).is_none() || requested_service(&request).is_none() {
        return Err(closed_error("malformed", StatusCode::BAD_REQUEST));
    }
    // `poll` is accepted and ignored: the target pair is always written.
    Ok(ProxyBody {
        wrapper,
        device_id,
        request,
    })
}

/// Read the 8 MiB bounded body; `None` means the closed 413 response.
#[allow(clippy::result_large_err)] // the closed error answer is the wire Response every door returns
async fn read_body(request: Request<Body>) -> Result<axum::body::Bytes, Response> {
    axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES)
        .await
        .map_err(|_| WireError::payload_too_large().into_response())
}

/// Handle one `POST /mcp` request.
pub(crate) async fn handle(state: &McpState, request: Request<Body>) -> Response {
    let control = match state.gate() {
        Ok(control) => control.clone(),
        Err(response) => return response,
    };
    let headers = request.headers().clone();
    let (credential, certificate) = match principal(&headers) {
        Ok(parsed) => parsed,
        Err((code, status)) => return closed_error(code, status),
    };
    let body = match read_body(request).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let parsed = match parse_wrapper(&body) {
        Ok(parsed) => parsed,
        Err(response) => return response,
    };
    let now = state.now_ms();
    let target = match control.resolve_wire_device(&parsed.device_id, now) {
        Ok(target) => target,
        Err(WireRefusal::Unknown | WireRefusal::PolicyDenied) => {
            return closed_error("unknown", StatusCode::FORBIDDEN);
        }
    };
    // Two credential shapes reach this door:
    // - a portable principal, bound to this target (`mcp:<peer>`) over the inner request, keeps
    //   its exact existing verification and is forwarded unchanged;
    // - a page-door credential (the page's own `page:<32 hex>` target and `PageApi` binding over
    //   the wrapper) is verified by the page door and bridged into a short-lived target-bound
    //   child credential before it enters the same shared forward/target-admission path.
    let bridged: BridgedCredential;
    let (principal, principal_subkey) = if is_page_credential(&credential) {
        bridged = match bridge_page_credential(
            state,
            control.as_ref(),
            &credential,
            &parsed.wrapper,
            &parsed.request,
            &target,
            now,
        ) {
            Ok(value) => value,
            Err(error) => return error.into_response(),
        };
        (&bridged.credential, bridged.subkey.as_ref())
    } else {
        // The proof is bound to the inner JSON-RPC request, exactly S1's target semantics: the
        // target and self admission passes verify the same credential against `Mcp` over the
        // forwarded request, so a proof the entry accepts is one the target can accept unchanged.
        let binding = RequestBinding::Mcp(&parsed.request);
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
        (&credential, certificate.as_ref())
    };
    let route = match issue_route_for_target(state, control.as_ref(), &target, now).await {
        Ok(route) => route,
        Err(response) => return response,
    };
    let tool = crate::remote::requested_tool(&parsed.request).map(str::to_owned);
    let call = PrincipalCall {
        target: &target,
        route_id: proxy_route(),
        principal,
        principal_subkey,
        route: route.as_ref(),
        mcp: parsed.request,
        caller: Caller::Console,
        token_id: None,
        tool: tool.as_deref(),
    };
    forward_principal(state, call).await
}

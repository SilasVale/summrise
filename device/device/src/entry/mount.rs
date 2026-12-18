//! The hub entry's in-process control mount: the control crate's operator router behind the
//! entry's assertion/CSRF gate and one ingress row per dispatched request, plus the one
//! pre-assertion row (`POST /devices`) outside that gate.
//!
//! The gate is the entry's one auth truth for control rows: the assertion cookie is verified
//! once here (root or chained epoch subkey, workspace pin, window, replay) and inserted as the
//! control crate's `VerifiedPrincipal`; the control handlers never verify it again and never
//! trust a header or body claim. Origin/CSRF is the entry's existing `check_origin` rule, so a
//! foreign origin is the same closed `entry_cross_origin` refusal as on the sign-in routes.
//! Pre-dispatch refusals (bad cookie, origin, path, malformed JSON) write no ingress row;
//! every request that reaches a control handler writes exactly one `entry_route` row after its
//! answer is known (`target: "console"` until C5d renames the control label).

use std::time::Instant;

use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{Method, Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::Router;
use serde_json::Value;
use summrise_control::preauth;
use summrise_control::serve::{router as control_router, ControlState, VerifiedPrincipal};

use super::audit::{self, Ingress};
use super::auth::{self, AuthError, CookieJar};
use super::door::{entry_error, DoorState};
use super::routes;

/// The largest control request body the gate buffers (the page's control calls are small JSON
/// documents); a larger body is the closed `413 entry_body_too_large`.
const MAX_CONTROL_BODY_BYTES: usize = 1024 * 1024;

/// The largest control answer the ingress row measures. Control answers are small JSON
/// documents; a response past this cap is a local fault, never a caller-visible difference.
const MAX_CONTROL_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

/// The control operator router: all 32 control rows behind the entry's verified-principal gate.
pub(crate) fn operator_router(state: DoorState, control: ControlState) -> Router {
    control_router(control)
        .layer(DefaultBodyLimit::max(MAX_CONTROL_BODY_BYTES))
        .layer(middleware::from_fn_with_state(state, operator_gate))
}

/// The one pre-assertion row (`POST /devices`): outside the assertion gate, behind the door's
/// host/hygiene/security layers that wrap the whole public router.
pub(crate) fn preauth_router(state: DoorState, control: ControlState) -> Router {
    preauth::router(control)
        .layer(DefaultBodyLimit::max(MAX_CONTROL_BODY_BYTES))
        .layer(middleware::from_fn_with_state(state, preauth_ingress))
}

/// Verify one operator control request, then dispatch it and write its one ingress row.
///
/// Order: CSRF/origin rule first (a cookie-bearing state-changing request from a foreign origin
/// is refused before any body is read), then the assertion cookie's presence, then the bounded
/// body parse (the proof binds the JSON body), then the one assertion verification. Only after
/// all of those pass does the control handler run.
async fn operator_gate(
    State(state): State<DoorState>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let started = Instant::now();
    let Some(auth) = state.auth.clone() else {
        // The mount is only added beside an auth state; a direct router test without one gets
        // the closed "not routed" answer rather than an unauthenticated handler.
        return entry_error(StatusCode::NOT_IMPLEMENTED, "entry_not_routed", None);
    };
    let (parts, body) = request.into_parts();
    let method = parts.method.clone();
    let path = parts.uri.path().to_owned();
    let cookies = CookieJar::from_headers(&parts.headers);
    if let Err(error) = auth::check_origin(
        &method,
        &parts.headers,
        &state.allowed_hosts,
        &cookies,
        false,
    ) {
        return auth::auth_error(error);
    }
    let Some(assertion) = cookies.assertion.clone() else {
        return auth::auth_error(AuthError::Missing);
    };
    let bytes = match axum::body::to_bytes(body, MAX_CONTROL_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => return auth::auth_error(AuthError::TooLarge),
    };
    let body_value = if bytes.is_empty() {
        None
    } else {
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(value) => Some(value),
            Err(_) => return auth::auth_error(AuthError::BadRequest),
        }
    };
    let verified = match auth.verify(&assertion, method.as_str(), &path, body_value) {
        Ok(verified) => verified,
        Err(error) => return auth::auth_error(error),
    };
    let principal = VerifiedPrincipal {
        workspace: verified.workspace,
        principal_id: verified.principal_id,
        role: verified.role,
        epoch: verified.epoch,
        expires_at_ms: verified.expires_at_ms,
    };
    let mut request = Request::from_parts(parts, Body::from(bytes));
    request.extensions_mut().insert(principal);
    let response = next.run(request).await;
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    measure_and_record(&state, &method, &path, response, elapsed_ms).await
}

/// Dispatch one pre-auth request and write its one ingress row; there is no assertion or CSRF
/// check here (the signed proof and the one-time code are the authority).
async fn preauth_ingress(
    State(state): State<DoorState>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let started = Instant::now();
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let response = next.run(request).await;
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    measure_and_record(&state, &method, &path, response, elapsed_ms).await
}

/// Measure one dispatched control answer and write its one `entry_route` ingress row.
///
/// The row is a routing record, never a decision: it carries the matrix id, the status, the
/// body length, the latency and a fresh 32-hex trace, and drops the row (never the answer) if
/// it cannot be written.
async fn measure_and_record(
    state: &DoorState,
    method: &Method,
    path: &str,
    response: Response,
    elapsed_ms: u64,
) -> Response {
    let status = response.status();
    let (parts, body) = response.into_parts();
    let bytes: Bytes = match axum::body::to_bytes(body, MAX_CONTROL_RESPONSE_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            // A control answer past the measurement cap is a local fault; keep the status but
            // do not buffer unbounded memory and do not pretend to know the body length.
            let mut rebuilt = entry_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "entry_control_response",
                None,
            );
            *rebuilt.status_mut() = status;
            return rebuilt;
        }
    };
    if let Ok(classified) = routes::classify(method, path) {
        let trace = auth::random_hex(16);
        audit::record(
            &state.audit,
            Ingress {
                request_id: &trace,
                // O9: keep the existing control target label until C5d renames it.
                target: "console",
                route: classified.id,
                status: status.as_u16(),
                bytes: bytes.len() as u64,
                latency_ms: elapsed_ms,
                tool: None,
                cause: None,
                stages: None,
            },
        )
        .await;
    }
    Response::from_parts(parts, Body::from(bytes))
}

#[cfg(test)]
mod tests;

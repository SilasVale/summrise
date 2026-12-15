//! The browser entry's one call: verify the assertion offline, ask the router, dial, relay.
//!
//! A child of [`super`]: the door armed the router and the legs; this module is the handler they
//! reach. It is a forwarder, never an authorization point - the target's one admission pass still
//! runs the one `authorize` and writes the one audit begin/end pair.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::Value;

use super::door::BrowserEntry;
use super::route::{RouteRefusal, RouteRequest};
use super::{call_id, check_route, principal, refuse, requested_service};
use summrise_protocol::{PrincipalCredential, SubkeyCertificate};

/// One browser call: verify the assertion offline, ask the router, dial, relay.
///
/// The order is forced: the assertion's holder proof is bound to the target door, so the entry
/// learns the target from the signed route first, checks the route's signature before believing
/// it, and only then verifies the credential against `mcp:<target>`. The workspace claim is
/// compared with this device's pin *before* the router is asked, so a foreign workspace is the
/// same plain `unknown` as an unresolved name and no route is minted for it.
pub(crate) async fn call(
    State(entry): State<Arc<BrowserEntry>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (credential, certificate) = match principal(&headers) {
        Ok(parsed) => parsed,
        Err((code, status)) => return refuse(status, code),
    };
    let mcp: Value = match serde_json::from_slice(&body) {
        Ok(mcp) => mcp,
        Err(_) => return refuse(StatusCode::BAD_REQUEST, "malformed"),
    };
    relay(&entry, credential, certificate, mcp, None).await
}

/// Relay one parsed call to the device the signed route names.
///
/// Shared by the browser door (`/entry/mcp`, which lets the service name choose the device) and
/// the target MCP rows (`/mcp`, `/mcp/:id`, which name the device themselves): `expected_device`
/// is one additional fact check, never a second authorization. The target's one admission pass
/// remains the only decision.
pub(crate) async fn relay(
    entry: &BrowserEntry,
    credential: PrincipalCredential,
    certificate: Option<SubkeyCertificate>,
    mcp: Value,
    expected_device: Option<&str>,
) -> Response {
    let Some(pin) = entry.pin.clone().or_else(crate::node::current_pin) else {
        // Not enrolled yet: the same typed answer as a router that cannot be asked.
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
    };
    let Some(call) = call_id(&mcp) else {
        return refuse(StatusCode::BAD_REQUEST, "malformed");
    };
    let Some(service) = requested_service(&mcp) else {
        return refuse(StatusCode::BAD_REQUEST, "malformed");
    };
    let claims = &credential.assertion.assertion;
    if claims.workspace != pin.workspace() {
        // Another workspace's principal is not this device's business: same answer as unknown,
        // and no route is asked for, so no name or id can travel back.
        return refuse(StatusCode::FORBIDDEN, "unknown");
    }

    let route = match entry
        .routes
        .route(RouteRequest {
            credential: &credential,
            service: &service,
            workspace: &claims.workspace,
            // The ask names the same device the caller named, so the issuer answers for that
            // device; the comparison against the signed route below stays as defence in depth
            // behind it (an issuer that signed for another device is still refused, un-dialed).
            device: expected_device,
        })
        .await
    {
        Ok(route) => route,
        Err(refusal) => {
            let status = match refusal {
                RouteRefusal::Unknown => StatusCode::FORBIDDEN,
                RouteRefusal::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
            };
            return refuse(status, refusal.code());
        }
    };
    let now = u64::try_from(crate::http::now_ms()).unwrap_or(0);
    if let Err(code) = check_route(&route, &entry.subkey, &entry.peer_id, now) {
        return refuse(StatusCode::BAD_GATEWAY, code);
    }
    // The verified route is this entry's directory fact: who offers this service in
    // this workspace, at this epoch. Recorded before the credential is verified —
    // the signature is already believed, whatever the holder proof then decides.
    let grant = &route.grant.route_grant;
    if let Ok(registration) = summrise_protocol::directory::DirectoryRegistration::new(
        &grant.workspace,
        &grant.target,
        grant.service.name.clone(),
        &grant.target,
        grant.grant_epoch,
    ) {
        entry.directory.insert(registration);
    }
    let target = grant.target.clone();
    if let Some(device) = expected_device {
        if target != device {
            // The signed route names another device than the caller asked for. The answer is the
            // same bare `unknown` an unresolved name gets: no device id travels back.
            return refuse(StatusCode::FORBIDDEN, "unknown");
        }
    }
    let door = format!("mcp:{target}");
    let request = crate::principal::RequestBinding::Mcp(&mcp);
    // The assertion's signature is checked with the root, or with the epoch subkey the
    // credential's certificate chains to it. A chain that does not verify is the same bare
    // `unauthorized` a bad signature is: which check failed names nothing to the caller.
    let verify_key = match entry
        .subkey
        .assertion_key(certificate.as_ref(), claims.grant_epoch, now)
    {
        Ok(key) => key,
        Err(_) => return refuse(StatusCode::FORBIDDEN, "unauthorized"),
    };
    let verified = crate::principal::verify_with_key_for_request(
        &credential,
        crate::principal::AssertionContext {
            workspace_pin: Some((pin.workspace(), pin.grant_epoch())),
            target: &door,
            now_ms: now,
            enforce_max_age: crate::remote::c4_max_age_enabled(),
            enforce_confirm: crate::remote::c4_epoch_confirm_enabled(),
            pin_confirmed: pin.is_confirmed(),
        },
        &request,
        &entry.replay,
        Some(&verify_key),
    );
    if verified.is_err() {
        // The closed code only: a refusal sentence could name an audience or a workspace.
        return refuse(StatusCode::FORBIDDEN, "unauthorized");
    }

    // One ingress/routing row, before the call: the entry is not the decision point, so the row
    // defers and the target's own admission writes the one begin/end pair. The answer body is
    // never written anywhere here.
    let audit = crate::mcp::Audit::new(&entry.data);
    crate::ops_console::ingress_row(&audit, &target, &call).await;

    match entry
        .calls
        .forward(&route, credential, certificate.as_ref(), mcp, &call)
        .await
    {
        Ok(answer) => Json(answer).into_response(),
        Err(refusal) => refuse(StatusCode::BAD_GATEWAY, refusal.code()),
    }
}

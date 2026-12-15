//! The peer door's replacement (`/peer/resolve` is **not** a route at the hub entry) and the
//! in-process route issuance the browser entry and the token doors consume.
//!
//! Moved from the console's `http/workspace/peer.rs`: what used to be an HTTP call from the
//! entry to the console's peer door is now one in-process function over the control role's
//! directory, registry, workspace policy, signed revocation snapshot and configured mesh
//! broker. The rules are the console's:
//!
//! - the caller is the entry-verified principal; a foreign workspace or a role that may not
//!   call services is refused;
//! - the service resolves through the workspace-scoped service directory, admitted by the
//!   workspace's one tenancy decision (`admits_service`: open/strict profile, device grant, or
//!   service ACL; a share is for a foreign caller and never widens a local one);
//! - a revoked peer gets no route;
//! - the target's candidates come from the configured broker through the
//!   [`RouteBroker`](super::super::state::RouteBroker) seam (production: the mesh rendezvous
//!   lookup; tests inject a fake);
//! - the route is signed by the current epoch subkey (`mint_route`; no root fallback) with the
//!   **hub node id** as the caller, the target peer as the target, `mcp://<peer>` as the
//!   service, a one-shot 16-hex id and the configured `route_ttl_ms` (30 s default).
//!
//! [`route_for_target`] is the same issuance for a target another door already resolved (S4's
//! `/mcp`, principal and grant-bearer paths). Neither function writes an ingress row, a
//! throttled denial or a mesh frame: the caller's door owns its wire and its row.

use axum::http::StatusCode;
use summrise_protocol::route::{
    CandidateKind as RouteCandidateKind, RouteCandidate, MAX_ROUTE_CANDIDATES,
};
use summrise_protocol::{ServiceName, ServiceRef, SubkeyCertificate, UriScheme};

use crate::audit::Entry;
use crate::router::{IssuedRoute, TargetGrantInput};
use crate::token::{DeviceRef, Resolution};
use crate::workspace::Role;

use super::super::state::{store_role, ControlState, VerifiedPrincipal};
use super::mesh::effective_mesh;

/// What the browser entry asks the control role for one route: the verified caller's workspace
/// and role, the validated service, and the device when the calling row already named one.
pub struct BrowserRouteRequest<'a> {
    /// The verified caller's workspace, 32 lowercase hex (from the signed assertion).
    pub workspace: &'a str,
    /// The verified caller's role: a member may not call a service.
    pub role: Role,
    /// The service the call names (already parsed by the one `ServiceName` rule).
    pub service: &'a ServiceName,
    /// The device the caller already named, when the calling row named one. The resolved
    /// holder must be exactly this device.
    pub device: Option<&'a str>,
    /// The issue instant, Unix milliseconds.
    pub now_ms: u64,
}

/// One route the browser entry believed: the target it resolved, and the signed route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserRoute {
    /// The target the signed route names.
    pub target: DeviceRef,
    /// The signed route grant and its epoch subkey certificate (always present: subkey-only).
    pub route: IssuedRoute,
}

impl BrowserRoute {
    /// The route envelope the entry verifies and forwards.
    pub fn envelope(&self) -> &summrise_protocol::route::RouteGrantEnvelope {
        &self.route.envelope
    }

    /// The epoch subkey certificate that chains the signing key to the pinned root.
    pub fn certificate(&self) -> Option<&SubkeyCertificate> {
        self.route.subkey.as_ref()
    }
}

/// Why no browser route was issued. Closed and fieldless: no variant names a device, a service
/// or a workspace. A door maps [`BrowserRouteRefusal::Unavailable`] to its 503 `unavailable`
/// answer and every other variant to its 403 `unknown` answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserRouteRefusal {
    /// The caller's workspace is not the hosted one, or its role may not call services.
    CallerRefused,
    /// The service resolved to no admitted, registered, non-revoked holder (or to another
    /// device than the one named).
    Unknown,
    /// Two or more admitted holders offer the service: the caller must name one.
    AmbiguousService,
    /// One device resolved and the workspace profile refused it.
    PolicyDenied,
    /// The resolved device's identity is revoked.
    Revoked,
    /// No broker is configured, the lookup failed or named no candidates, or the subkey could
    /// not sign the route.
    Unavailable,
}

impl BrowserRouteRefusal {
    /// The console peer door's closed wire code for this refusal.
    pub fn code(self) -> &'static str {
        match self {
            BrowserRouteRefusal::CallerRefused => "operator_required",
            BrowserRouteRefusal::Unknown
            | BrowserRouteRefusal::PolicyDenied
            | BrowserRouteRefusal::Revoked => "workspace_policy_denied",
            BrowserRouteRefusal::AmbiguousService => "ambiguous_service",
            BrowserRouteRefusal::Unavailable => "unavailable",
        }
    }

    /// The HTTP status the console peer door's mapping gives this refusal: 503 for
    /// `Unavailable`, 403 for every other refusal.
    pub fn status(self) -> StatusCode {
        match self {
            BrowserRouteRefusal::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::FORBIDDEN,
        }
    }
}

/// Why a route-only issuance for an already-resolved target produced no route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteIssueRefusal {
    /// The target is no longer a registered device of this workspace, or its identity is
    /// revoked.
    Revoked,
    /// No broker view, no candidates, or the subkey could not sign the route.
    Unavailable,
}

impl RouteIssueRefusal {
    /// The closed wire code (`unavailable` for both: a route that cannot be issued is a 503 at
    /// the target doors).
    pub fn code(self) -> &'static str {
        "unavailable"
    }

    /// The wire status the target doors answer: 503.
    pub fn status(self) -> StatusCode {
        StatusCode::SERVICE_UNAVAILABLE
    }
}

/// Resolve one service for the browser entry and sign its route (in-process replacement for
/// the entry's old `POST /peer/resolve` call to the console).
///
/// A named `device` must be this workspace's registered device, must offer the service and must
/// be admitted; when no device is named the directory's admitted holders decide (one resolves,
/// several are `AmbiguousService`, none is `Unknown`). The resolved device must pass the
/// workspace policy, must not be in the signed revocation snapshot, and its candidates must come
/// from the configured broker. The route's caller is the hub's own node id; its target is the
/// resolved peer; its service is `mcp://<peer>`; its id is a fresh one-shot 16-hex value; its TTL
/// is `ControlConfig.route_ttl_ms` (30 s default). The signing key is the current epoch subkey —
/// a stale/broken chain refuses `Unavailable`, never a root signature.
pub async fn route_for_browser(
    state: &ControlState,
    request: BrowserRouteRequest<'_>,
) -> Result<BrowserRoute, BrowserRouteRefusal> {
    let workspace = state.workspace();
    if request.workspace != workspace.id.as_hex() || !request.role.may_call_services() {
        return Err(BrowserRouteRefusal::CallerRefused);
    }
    let host = workspace.id;
    let service = request.service;
    let restricted = request.device;

    // Registry rows for this workspace: the authority on which devices exist.
    let devices: Vec<DeviceRef> = state
        .role()
        .devices
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .list_for(&host)
        .into_iter()
        .map(|device| DeviceRef {
            wire_id: device.id,
            name: device.name,
            peer_id: device.public_key,
        })
        .collect();

    let resolved: DeviceRef = match restricted {
        // A named target: it must be registered, offer the service, and be admitted. No
        // directory ambiguity can hide a device the caller already named.
        Some(expected) => {
            let Some(device) = devices
                .iter()
                .find(|device| device.wire_id == expected || device.peer_id == expected)
                .cloned()
            else {
                return Err(BrowserRouteRefusal::Unknown);
            };
            let offered = state
                .directory()
                .resolve(&host, &device.wire_id, service)
                .is_some();
            if !offered {
                return Err(BrowserRouteRefusal::Unknown);
            }
            if !workspace.admits_service(&host, &device.wire_id, service.as_str()) {
                return Err(BrowserRouteRefusal::PolicyDenied);
            }
            device
        }
        None => {
            let admitted = state
                .directory()
                .resolve_admitted(&host, service, |device_id| {
                    devices.iter().any(|device| device.wire_id == device_id)
                        && workspace.admits_service(&host, device_id, service.as_str())
                });
            match admitted {
                crate::directory::D2dResolution::Resolved(device_id) => {
                    let device = devices
                        .iter()
                        .find(|device| device.wire_id == device_id)
                        .cloned()
                        .ok_or(BrowserRouteRefusal::Unknown)?;
                    device
                }
                crate::directory::D2dResolution::Ambiguous(_) => {
                    return Err(BrowserRouteRefusal::AmbiguousService);
                }
                crate::directory::D2dResolution::Unknown => {
                    // Distinguish "the profile refused the only holder" from "nobody offers
                    // it": the console's peer door answered workspace_policy_denied for a
                    // resolved-but-refused device, and both are 403 at the entry.
                    let holders: Vec<String> = state
                        .directory()
                        .holders(&host, service)
                        .into_iter()
                        .map(str::to_owned)
                        .collect();
                    let offered = devices
                        .iter()
                        .any(|device| holders.contains(&device.wire_id));
                    if offered
                        && !holders
                            .iter()
                            .any(|id| workspace.admits_service(&host, id, service.as_str()))
                    {
                        return Err(BrowserRouteRefusal::PolicyDenied);
                    }
                    return Err(BrowserRouteRefusal::Unknown);
                }
            }
        }
    };

    // A revoked identity is no route at all.
    if state.role().revocations.is_revoked(&resolved.wire_id)
        || state.role().revocations.is_revoked(&resolved.peer_id)
    {
        return Err(BrowserRouteRefusal::Revoked);
    }
    // The workspace profile is the second authorization rule after the directory's admission.
    if !workspace.permits_device(&resolved.wire_id) {
        return Err(BrowserRouteRefusal::PolicyDenied);
    }

    let route = issue_route_for_target(state, &resolved, request.now_ms)
        .await
        .map_err(|refusal| match refusal {
            RouteIssueRefusal::Revoked => BrowserRouteRefusal::Revoked,
            RouteIssueRefusal::Unavailable => BrowserRouteRefusal::Unavailable,
        })?;
    Ok(BrowserRoute {
        target: resolved,
        route,
    })
}

/// [`route_for_browser`] for a caller that already holds the entry-verified principal
/// extension: the convenience the browser door's `RouteSource` adapter calls. A foreign
/// workspace, a stale epoch or a role that may not call services is `CallerRefused`.
pub async fn route_for_principal(
    state: &ControlState,
    principal: &VerifiedPrincipal,
    service: &ServiceName,
    device: Option<&str>,
    now_ms: u64,
) -> Result<BrowserRoute, BrowserRouteRefusal> {
    let workspace = state.workspace();
    if principal.workspace != workspace.id.as_hex() || principal.epoch < workspace.grant_epoch {
        return Err(BrowserRouteRefusal::CallerRefused);
    }
    route_for_browser(
        state,
        BrowserRouteRequest {
            workspace: &principal.workspace,
            role: store_role(principal.role),
            service,
            device,
            now_ms,
        },
    )
    .await
}

/// Sign one route to an already-resolved target for a browser-principal, grant-bearer or token
/// call: the route-only issuance S4's `/mcp` and `/mcp/:device` doors use after they resolved
/// and authorized the target. The target must still be a registered device of this workspace
/// with the peer id the registry row names, and must not be revoked; the candidates come from
/// the configured broker; the subkey signs (no root fallback). The caller is the hub's node id.
pub async fn route_for_target(
    state: &ControlState,
    target: &DeviceRef,
    now_ms: u64,
) -> Result<IssuedRoute, RouteIssueRefusal> {
    issue_route_for_target(state, target, now_ms).await
}

/// The shared target route issuance (also used by `token::prepare`): verify the target is a
/// registered device whose row names the peer id, check revocation, look up candidates, sign.
pub(crate) async fn issue_route_for_target(
    state: &ControlState,
    target: &DeviceRef,
    now_ms: u64,
) -> Result<IssuedRoute, RouteIssueRefusal> {
    let role = state.role();
    let workspace = role.workspace_id();
    {
        let devices = role
            .devices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(row) = devices.get_for(&target.wire_id, &workspace) else {
            return Err(RouteIssueRefusal::Unavailable);
        };
        // A caller-supplied DeviceRef may not name another peer than the registry row does.
        if row.public_key != target.peer_id {
            return Err(RouteIssueRefusal::Unavailable);
        }
    }
    if role.revocations.is_revoked(&target.peer_id) {
        return Err(RouteIssueRefusal::Revoked);
    }
    let Some((broker, trust)) = effective_mesh(state) else {
        return Err(RouteIssueRefusal::Unavailable);
    };
    let candidates = state
        .route_broker()
        .candidates(&broker, &trust, &target.peer_id, now_ms)
        .await
        .map_err(|_| RouteIssueRefusal::Unavailable)?;
    let mut route_candidates: Vec<RouteCandidate> = Vec::new();
    for candidate in candidates.iter().take(MAX_ROUTE_CANDIDATES) {
        let kind = match candidate.kind {
            summrise_mesh::CandidateKind::Udp => RouteCandidateKind::Udp,
            summrise_mesh::CandidateKind::Tcp => RouteCandidateKind::Tcp,
        };
        let built = RouteCandidate::new(kind, &candidate.addr)
            .map_err(|_| RouteIssueRefusal::Unavailable)?;
        route_candidates.push(built);
    }
    if route_candidates.is_empty() {
        return Err(RouteIssueRefusal::Unavailable);
    }
    // The internal route service is `mcp://<peer>`: the peer id is 64 lowercase hex, which is
    // exactly one valid service name.
    let service =
        ServiceName::parse(&target.peer_id).map_err(|_| RouteIssueRefusal::Unavailable)?;
    let workspace_hex = workspace.as_hex();
    let id = crate::hex::encode(&crate::auth::random_32()[..8]);
    let input = TargetGrantInput {
        target: &target.peer_id,
        service: ServiceRef::new(UriScheme::Mcp, service),
        workspace: &workspace_hex,
        caller: state.hub_node_id(),
        grant_epoch: role.grant_epoch(),
        id: &id,
        candidates: &route_candidates,
        now_ms,
        ttl_ms: role.config.route_ttl_ms,
    };
    role.mint_route(input)
        .map_err(|_| RouteIssueRefusal::Unavailable)
}

/// Record one browser route refusal in the control audit as a `denied` row (the console's peer
/// door wrote `denied` rows for refused resolutions; the browser entry's ingress row is its
/// own). The detail is the closed resolution name; the row names no device and no trace.
pub async fn record_browser_refusal(state: &ControlState, resolution: &Resolution, _now_ms: u64) {
    let detail = crate::token::resolution_detail(resolution);
    let status = crate::token::resolution_status(resolution);
    if status == StatusCode::OK {
        return;
    }
    state
        .audit()
        .append(&Entry {
            ts_ms: state.now_ms(),
            kind: "denied",
            device_id: None,
            status: status.as_u16(),
            detail: Some(detail),
            tool: None,
            token_id: None,
            caller: None,
            trace: None,
            txn: None,
            machine_seq: None,
            actor: None,
        })
        .await;
}

//! The peer door: `/peer/resolve` admits one node to a service another node registered, and mints
//! the signed route when this console can name the target's way in.
//!
//! Split from `http/workspace.rs` (its first cut): the caller extractor, the resolve handler and
//! its route grant. `http/workspace.rs` re-exports the handler, so the router keeps reading
//! `workspace::resolve_peer`.

use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use summrise_protocol::{ServiceName, ServiceRef, UriScheme};

use crate::audit::Caller;
use crate::auth::random_32;
use crate::directory::D2dResolution;
use crate::hex;
use crate::http::{live_token, ApiError, AppState, AuditFacts, TokenRefusal};
use crate::workspace::{Role, WorkspaceId};

/// The caller of the peer door: the one node a device token names, or an operator session.
pub(crate) struct PeerCaller {
    /// The workspace the caller acts in. A token's is this console's; a session carries its own
    /// (which the session store already refused unless it is this workspace's).
    workspace: WorkspaceId,
    /// The role the credential carries: a member may not call a service.
    role: Role,
    /// The calling node, when the credential is a device token scoped to exactly one machine.
    node: Option<String>,
    /// The permanent token record that authenticated the call, when one did.
    token_id: Option<String>,
    /// The token's own tool list: it narrows the services this caller may ask for. `None` for a
    /// session, whose role is the whole question.
    tools: Option<Vec<String>>,
}

#[axum::async_trait]
impl axum::extract::FromRequestParts<AppState> for PeerCaller {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        if let Some(token) = crate::mcp::bearer_value(&parts.headers) {
            if token.starts_with(crate::tokens::TOKEN_PREFIX) {
                let record = match live_token(state, token) {
                    Ok(record) => record,
                    Err(TokenRefusal::Unauthenticated(detail)) => {
                        return Err(state
                            .refuse_as(None, ApiError::unauthorized(), detail)
                            .await)
                    }
                    Err(_) => {
                        return Err(state
                            .refuse_as(None, ApiError::unauthorized(), "unauthorized")
                            .await)
                    }
                };
                let ids = record
                    .device_ids
                    .clone()
                    .unwrap_or_else(|| vec![record.device_id.clone()]);
                // A node is exactly one machine. An aggregate token is an operator credential,
                // not a caller that could be told apart from the node it names.
                if ids.len() != 1 {
                    return Err(state
                        .deny(None, ApiError::forbidden("caller_not_a_node"))
                        .await);
                }
                return Ok(Self {
                    workspace: state.workspace_id(),
                    role: record.role.unwrap_or(Role::Operator),
                    node: ids.into_iter().next(),
                    token_id: Some(record.id),
                    tools: Some(record.tools),
                });
            }
        }
        if let Some(session) = state.session_from(&parts.headers) {
            return Ok(Self {
                workspace: session.workspace,
                role: session.role,
                node: None,
                token_id: None,
                tools: None,
            });
        }
        Err(state
            .refuse_as(None, ApiError::unauthorized(), "unauthorized")
            .await)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PeerResolve {
    service: String,
}

/// `POST /peer/resolve`: one node asks to reach a service another node registered.
///
/// One authentication, one tenancy decision ([`Workspace::admits_service`]), one audit row. The
/// directory resolves the name inside this console's workspace only; the workspace admits the
/// caller by profile and service ACL (same workspace) or by exactly one explicit share (another
/// workspace); the credential's own tool list narrows either. A refusal is a bare wire code - it
/// names no node, no service it did not receive and no workspace.
pub(crate) async fn resolve_peer(
    State(app): State<AppState>,
    caller: PeerCaller,
    Json(request): Json<PeerResolve>,
) -> Response {
    let Ok(service) = ServiceName::parse(&request.service) else {
        return app
            .deny(None, ApiError::bad_request("invalid_service"))
            .await
            .into_response();
    };
    let tool_allows = caller
        .tools
        .as_ref()
        .is_none_or(|tools| tools.iter().any(|tool| tool == service.as_str()));
    let workspace = app.workspace();
    // Each refusal is (wire code, audit detail): a revoked target collapses to the same wire
    // answer as an unknown name, while the door's one row still says why.
    let decided: Result<String, (&'static str, &'static str)> = if !caller.role.may_call_services()
    {
        Err(("operator_required", "operator_required"))
    } else if !tool_allows {
        Err(("tool_not_permitted", "tool_not_permitted"))
    } else {
        match app
            .channels
            .resolve_peer(&workspace.id, &service, |device_id| {
                workspace.admits_service(&caller.workspace, device_id, service.as_str())
            }) {
            // A revoked identity is no route at all: same wire answer as an unknown name, its
            // own denial detail, and no device id or RouteGrant leaves this door.
            D2dResolution::Resolved(device_id) if app.revocations().is_revoked(&device_id) => {
                Err(("workspace_policy_denied", "revoked_peer"))
            }
            D2dResolution::Resolved(device_id) => Ok(device_id),
            D2dResolution::Ambiguous(_) => Err(("ambiguous_service", "ambiguous_service")),
            // An unadmitted holder and an unknown name are the same answer.
            D2dResolution::Unknown => Err(("workspace_policy_denied", "workspace_policy_denied")),
        }
    };
    match decided {
        Ok(device_id) => {
            app.record_facts(AuditFacts {
                kind: "peer.resolve",
                device_id: Some(&device_id),
                status: StatusCode::OK,
                detail: Some("resolved"),
                tool: Some(service.as_str()),
                token_id: caller.token_id.as_deref(),
                caller: Some(if caller.node.is_some() {
                    Caller::Client
                } else {
                    Caller::Console
                }),
                trace: None,
                txn: None,
                machine_seq: None,
            })
            .await;
            // The route is additive: the same one decision and the same one row, plus a signed
            // routing fact when this console can name the target's way in.
            let route = if crate::router::route_grant_on() {
                peer_route(&app, &caller, &service, &device_id).await
            } else {
                None
            };
            let mut answer = json!({ "resolution": "resolved", "device": device_id });
            if let Some(route) = route {
                match serde_json::to_value(&route) {
                    Ok(value) => answer["route"] = value,
                    Err(_) => eprintln!("summrise-console: the peer route did not serialize"),
                }
            }
            Json(answer).into_response()
        }
        Err((code, detail)) => {
            app.record_facts(AuditFacts {
                kind: "denied",
                device_id: None,
                status: StatusCode::FORBIDDEN,
                detail: Some(detail),
                tool: Some(service.as_str()),
                token_id: caller.token_id.as_deref(),
                caller: Some(if caller.node.is_some() {
                    Caller::Client
                } else {
                    Caller::Console
                }),
                trace: None,
                txn: None,
                machine_seq: None,
            })
            .await;
            ApiError::forbidden(code).into_response()
        }
    }
}

/// The signed route for one resolved peer, when this console can name a way in.
///
/// This is not a second decision: the peer door already resolved and admitted the target and
/// writes its one row either way. The grant only says *where* the admitted caller may dial it, and
/// the target still runs its one admission pass. `None` - no node identity, no broker view, no
/// candidate, or a value the wire reader refuses - leaves the door's existing answer exactly as it
/// was, so no new refusal code and no name is ever invented here.
async fn peer_route(
    app: &AppState,
    caller: &PeerCaller,
    service: &ServiceName,
    target: &str,
) -> Option<summrise_protocol::route::RouteGrantEnvelope> {
    use summrise_protocol::route::{
        CandidateKind as RouteCandidateKind, RouteCandidate, MAX_ROUTE_CANDIDATES,
    };

    use crate::router::{issue_route_for, TargetGrantInput, PEER_ROUTE_TTL_MS};

    // An operator session is not a node: a route names the peer id the mesh authenticates, and
    // only a device token carries one.
    let caller_peer = caller.node.as_deref()?;
    // No RouteGrant to a revoked target, whatever resolved it: the snapshot is checked at the
    // one minting site as well as at the door that resolved the name.
    if app.revocations().is_revoked(target) {
        return None;
    }
    let broker = app.mesh_broker.as_deref()?;
    let now_ms = (app.now)();
    // The broker is candidate liveness, never presence: the directory already said the target is
    // online, and this only reads the addresses a dial would try.
    let registered = summrise_mesh::lookup_candidates(
        broker,
        target,
        now_ms,
        Duration::from_secs(3),
        &app.mesh_broker_trust,
    )
    .await
    .ok()?;
    let candidates: Vec<RouteCandidate> = registered
        .iter()
        .take(MAX_ROUTE_CANDIDATES)
        .map(|candidate| {
            let kind = match candidate.kind {
                summrise_mesh::rendezvous::CandidateKind::Udp => RouteCandidateKind::Udp,
                summrise_mesh::rendezvous::CandidateKind::Tcp => RouteCandidateKind::Tcp,
            };
            RouteCandidate::new(kind, &candidate.addr)
        })
        .collect::<Result<_, _>>()
        .ok()?;
    if candidates.is_empty() {
        return None;
    }
    // One-shot id from the console's one CSPRNG: a route is a routing fact, not a bearer secret,
    // but a second use of the same id must still be refusable.
    let id = hex::encode(&random_32()[..8]);
    let workspace = caller.workspace.as_hex();
    issue_route_for(
        TargetGrantInput {
            target,
            service: ServiceRef::new(UriScheme::Mcp, service.clone()),
            workspace: &workspace,
            caller: caller_peer,
            grant_epoch: app.workspace().grant_epoch,
            id: &id,
            candidates: &candidates,
            now_ms,
            ttl_ms: PEER_ROUTE_TTL_MS,
        },
        &app.grant_key,
    )
    .ok()
}

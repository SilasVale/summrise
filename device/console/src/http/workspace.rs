//! The workspace routes: the trust profile, its mesh record, device grants, the service ACL,
//! cross-workspace shares, the peer door, and the P3 principals (members and joins).
//!
//! Split from `http.rs` (second cut) as one contiguous cluster: the handlers below were the
//! contiguous block between the token list and token creation, sharing the `admin_principal` /
//! `require_admin` / `require_operator` guards and the workspace views. The router in `http.rs`
//! still owns every path registration; this module owns only the handler bodies and their wire
//! shapes. Its reach into the parent is read-only plus the shared seams every operator route
//! uses: `AppState` and its workspace lock, the `OperatorSession` gate, `ApiError`, the audit
//! facts a refusal records, and the token lookup the peer door authenticates with. The three
//! guards are `pub(super)` because token creation, grant signing, the terminal stream and the
//! MCP door ask them from the parent module.

use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;
use summrise_protocol::{ServiceName, ServiceRef, UriScheme};

use crate::audit::Caller;
use crate::auth::random_32;
use crate::directory::D2dResolution;
use crate::hex;
use crate::joins::{IssueError as JoinIssueError, RedeemError as JoinRedeemError};
use crate::workspace::{
    Member, MemberError, MeshRecordError, MeshTrust, PolicyError, Principal, PrincipalId, Role,
    Workspace, WorkspaceId, WorkspacePolicy, WS_DEVICE_DENIED,
};

use super::{
    audit_device_id, broadcast_epoch, live_token, lock, new_session, secure_cookie, session_cookie,
    sign_in_origin_refused, ApiError, AppState, AuditFacts, AuthResponse, OperatorSession,
    TokenRefusal,
};

/// The grant list's bound. `workspace.json` is written whole on every change, so the list is capped
/// rather than allowed to grow with whatever an operator types.
const MAX_WORKSPACE_GRANTS: usize = 64;

/// The workspace as the page reads it: the profile in force (an explicit choice or the
/// principal-count default), the count it was computed from, and the explicit grants.
#[derive(Serialize)]
pub(super) struct WorkspaceView {
    id: String,
    name: String,
    policy: &'static str,
    principals: usize,
    granted: Vec<String>,
    /// The service ACL: one row per admitted `(device, service)` pair.
    service_grants: Vec<ServiceGrantView>,
    /// The explicit cross-workspace shares. The peer workspace id is deliberately absent: the
    /// admin entered it, and the wire answer never repeats a foreign workspace id.
    shares: Vec<ShareView>,
}

/// One service ACL row on the wire: the local device and the service it may serve.
#[derive(Serialize)]
pub(super) struct ServiceGrantView {
    device_id: String,
    service: String,
}

/// One share on the wire: its opaque revocation id and what it admits.
#[derive(Serialize)]
pub(super) struct ShareView {
    id: String,
    device_id: String,
    service: String,
}

fn workspace_view(workspace: &Workspace) -> WorkspaceView {
    WorkspaceView {
        id: workspace.id.as_hex(),
        name: workspace.name.clone(),
        policy: workspace.effective_policy().as_str(),
        principals: workspace.principals,
        granted: workspace.granted.clone(),
        service_grants: workspace
            .service_grants
            .iter()
            .map(|grant| ServiceGrantView {
                device_id: grant.device_id.clone(),
                service: grant.service.clone(),
            })
            .collect(),
        shares: workspace
            .shares
            .iter()
            .map(|share| ShareView {
                id: share.id.clone(),
                device_id: share.device_id.clone(),
                service: share.service.clone(),
            })
            .collect(),
    }
}

/// The admin guard shared by the two workspace writes.
///
/// A member of this workspace and an admin of another one get the same audited refusal, and the
/// wire never names the other workspace. A session's role is the first line and this is the second:
/// the check lives beside the write, not only in the setter.
fn may_administer(principal: &Principal, workspace: WorkspaceId) -> bool {
    principal.role.may_administer() && principal.workspace == workspace
}

/// The service-call guard: a member may read the console but may not invoke a device service.
///
/// The spec gives an operator "may call the services it is granted"; the admin's extra power is
/// over members, tokens and policy, not over tools. The workspace line is the same one the admin
/// guard draws: a foreign principal gets no service either.
fn may_call_services(principal: &Principal, workspace: WorkspaceId) -> bool {
    principal.role.may_call_services() && principal.workspace == workspace
}

pub(super) async fn admin_principal(
    app: &AppState,
    session: &OperatorSession,
) -> Result<Principal, ApiError> {
    let principal = session.principal;
    require_admin(app, &principal).await?;
    Ok(principal)
}

/// The admin guard for one principal: the write's second line beside the setter's own check.
///
/// A member or operator session now reaches the refusal, and
/// `a_non_admin_workspace_write_is_refused_and_audited` drives it against a real console and a
/// real audit, so this is not a predicate no caller can fail.
pub(super) async fn require_admin(app: &AppState, principal: &Principal) -> Result<(), ApiError> {
    if may_administer(principal, app.workspace_id()) {
        return Ok(());
    }
    Err(app
        .deny(None, ApiError::forbidden("workspace_policy_denied"))
        .await)
}

/// The service guard for one principal: an operator or admin of this workspace may call.
///
/// A member is authenticated but read-only, so the refusal is audited like the admin guard's: the
/// role, not the credential, is the fact a review needs.
pub(super) async fn require_operator(
    app: &AppState,
    principal: &Principal,
) -> Result<(), ApiError> {
    if may_call_services(principal, app.workspace_id()) {
        return Ok(());
    }
    Err(app
        .deny(None, ApiError::forbidden("operator_required"))
        .await)
}

/// `GET /workspace`: any authenticated member of the workspace may read its profile and grants.
pub(super) async fn read_workspace(
    State(app): State<AppState>,
    _: OperatorSession,
) -> Json<WorkspaceView> {
    Json(workspace_view(&app.workspace()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SetPolicy {
    policy: String,
}

/// `POST /workspace/policy`: an admin sets the profile explicitly. The stored value wins over the
/// principal-count default from then on, so a workspace never silently flips profile.
pub(super) async fn set_workspace_policy(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<SetPolicy>,
) -> Result<Json<WorkspaceView>, ApiError> {
    // Strict: the two stored names exactly, no case folding and no synonyms.
    let policy = match request.policy.as_str() {
        "open" => WorkspacePolicy::Open,
        "strict" => WorkspacePolicy::Strict,
        _ => {
            return Err(app
                .deny(None, ApiError::bad_request("invalid_policy"))
                .await)
        }
    };
    let principal = admin_principal(&app, &session).await?;
    // The write lock is held across the persist + audit await; the read state is locked only to
    // clone it and only again to commit, so no lock is held across an await.
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    match workspace
        .set_policy(&principal, policy, &app.data, (app.now)(), &app.audit)
        .await
    {
        Ok(_) => {
            *lock(&app.workspace) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => Err(app
            .deny(None, ApiError::forbidden("workspace_policy_denied"))
            .await),
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-console: the workspace policy was not persisted: {source}");
            Err(app
                .deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await)
        }
    }
}

/// The workspace's mesh record as the admin API answers it: not configured, or the broker and
/// the pins a client would trust. Pins are public keys, so naming them is safe.
#[derive(Serialize)]
pub(super) struct WorkspaceMeshView {
    configured: bool,
    broker: Option<String>,
    pins: Vec<String>,
}

fn workspace_mesh_view(mesh: Option<&MeshTrust>) -> WorkspaceMeshView {
    match mesh {
        Some(mesh) => WorkspaceMeshView {
            configured: true,
            broker: Some(mesh.broker.clone()),
            pins: mesh.pins_hex(),
        },
        None => WorkspaceMeshView {
            configured: false,
            broker: None,
            pins: Vec::new(),
        },
    }
}

/// `GET /workspace/mesh`: any operator reads the record devices are provisioned from.
pub(super) async fn read_workspace_mesh(
    State(app): State<AppState>,
    _: OperatorSession,
) -> Json<WorkspaceMeshView> {
    Json(workspace_mesh_view(app.workspace().mesh.as_ref()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SetMesh {
    broker: String,
    #[serde(default)]
    pins: Vec<String>,
}

/// `POST /workspace/mesh`: an admin writes the one record devices are provisioned from. The
/// record has no insecure escape - a public plaintext broker is refused by the mesh policy.
pub(super) async fn set_workspace_mesh(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<SetMesh>,
) -> Result<Json<WorkspaceMeshView>, ApiError> {
    let principal = admin_principal(&app, &session).await?;
    // The write lock is held across persist + audit, exactly like the policy write: two admin
    // changes cannot interleave their read-modify-write of the one workspace file.
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    match workspace
        .set_mesh(
            &principal,
            &request.broker,
            &request.pins,
            &app.data,
            (app.now)(),
            &app.audit,
        )
        .await
    {
        Ok(_) => {
            *lock(&app.workspace) = workspace.clone();
            Ok(Json(workspace_mesh_view(workspace.mesh.as_ref())))
        }
        Err(MeshRecordError::NotAdmin) => Err(app
            .deny(None, ApiError::forbidden("workspace_policy_denied"))
            .await),
        Err(MeshRecordError::Invalid(code)) => {
            Err(app.deny(None, ApiError::bad_request(code)).await)
        }
        Err(MeshRecordError::Persist(source)) => {
            eprintln!("summrise-console: the workspace mesh record was not persisted: {source}");
            Err(app
                .deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await)
        }
    }
}

/// `DELETE /workspace/mesh`: an admin clears the record; devices keep their last file until an
/// operator edits it (the rotation runbook in docs/OPERATIONS.md).
pub(super) async fn clear_workspace_mesh(
    State(app): State<AppState>,
    session: OperatorSession,
) -> Result<Json<WorkspaceMeshView>, ApiError> {
    let principal = admin_principal(&app, &session).await?;
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    match workspace
        .clear_mesh(&principal, &app.data, (app.now)(), &app.audit)
        .await
    {
        Ok(_) => {
            *lock(&app.workspace) = workspace.clone();
            Ok(Json(workspace_mesh_view(workspace.mesh.as_ref())))
        }
        Err(MeshRecordError::NotAdmin) => Err(app
            .deny(None, ApiError::forbidden("workspace_policy_denied"))
            .await),
        Err(MeshRecordError::Invalid(code)) => {
            Err(app.deny(None, ApiError::bad_request(code)).await)
        }
        Err(MeshRecordError::Persist(source)) => {
            eprintln!("summrise-console: the workspace mesh record was not cleared: {source}");
            Err(app
                .deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await)
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GrantDevice {
    device_id: String,
}

/// `POST /workspace/grants`: an admin records an explicit grant for one device of this workspace.
/// Under `strict` that grant is what admits the device; under `open` it changes nothing yet.
pub(super) async fn grant_workspace_device(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<GrantDevice>,
) -> Result<Json<WorkspaceView>, ApiError> {
    let principal = admin_principal(&app, &session).await?;
    // Strict: canonical lowercase 32-byte hex is the only form the audit may record.
    let Some(device_id) = audit_device_id(&request.device_id) else {
        return Err(app
            .deny(None, ApiError::bad_request("invalid_device_id"))
            .await);
    };
    // Only a device this workspace owns can be granted: a foreign id is refused with a bare wire
    // code and no device content.
    if let Err(error) = app.device_for(&principal, &device_id, WS_DEVICE_DENIED) {
        return Err(app.deny(Some(&device_id), error).await);
    }
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    if workspace.granted.len() >= MAX_WORKSPACE_GRANTS && !workspace.has_grant(&device_id) {
        return Err(app
            .deny(
                Some(&device_id),
                ApiError::bad_request("grant_limit_reached"),
            )
            .await);
    }
    match workspace
        .grant_device(&principal, &device_id, &app.data, (app.now)(), &app.audit)
        .await
    {
        Ok(_) => {
            *lock(&app.workspace) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => Err(app
            .deny(None, ApiError::forbidden("workspace_policy_denied"))
            .await),
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-console: the workspace grant was not persisted: {source}");
            Err(app
                .deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await)
        }
    }
}

/// The most service ACL rows one workspace may record.
const MAX_WORKSPACE_SERVICE_GRANTS: usize = 64;

/// The most cross-workspace shares one workspace may record.
const MAX_WORKSPACE_SHARES: usize = 32;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ServiceAclRequest {
    device_id: String,
    service: String,
}

/// The one validated `(device, service)` pair a service-ACL write names.
///
/// The device must be this workspace's own row - a foreign id is refused with a bare wire code
/// and no device content - and the service is the protocol's validated name, so an ACL row can
/// never hold a traversal-shaped or unbounded string.
async fn service_acl_target(
    app: &AppState,
    principal: &Principal,
    request: &ServiceAclRequest,
) -> Result<(String, ServiceName), ApiError> {
    let Some(device_id) = audit_device_id(&request.device_id) else {
        return Err(app
            .deny(None, ApiError::bad_request("invalid_device_id"))
            .await);
    };
    let Ok(service) = ServiceName::parse(&request.service) else {
        return Err(app
            .deny(None, ApiError::bad_request("invalid_service"))
            .await);
    };
    if let Err(error) = app.device_for(principal, &device_id, WS_DEVICE_DENIED) {
        return Err(app.deny(Some(&device_id), error).await);
    }
    Ok((device_id, service))
}

/// `POST /workspace/services`: an admin narrows the same-workspace default with one ACL row.
/// Under `strict` exactly the recorded services are callable; under `open` the row changes nothing
/// yet and is kept for the profile that will read it.
pub(super) async fn grant_workspace_service(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<ServiceAclRequest>,
) -> Result<Json<WorkspaceView>, ApiError> {
    let principal = admin_principal(&app, &session).await?;
    let (device_id, service) = service_acl_target(&app, &principal, &request).await?;
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    if workspace.service_grants.len() >= MAX_WORKSPACE_SERVICE_GRANTS
        && !workspace.has_service_grant(&device_id, service.as_str())
    {
        return Err(app
            .deny(
                Some(&device_id),
                ApiError::bad_request("grant_limit_reached"),
            )
            .await);
    }
    match workspace
        .grant_service(
            &principal,
            &device_id,
            service.as_str(),
            &app.data,
            (app.now)(),
            &app.audit,
        )
        .await
    {
        Ok(_) => {
            *lock(&app.workspace) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => Err(app
            .deny(None, ApiError::forbidden("workspace_policy_denied"))
            .await),
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-console: the service grant was not persisted: {source}");
            Err(app
                .deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await)
        }
    }
}

/// `POST /workspace/services/revoke`: an admin removes one ACL row. The epoch is not bumped: the
/// decision reads the ACL on every call, so the next call already sees the removal.
pub(super) async fn revoke_workspace_service(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<ServiceAclRequest>,
) -> Result<Json<WorkspaceView>, ApiError> {
    let principal = admin_principal(&app, &session).await?;
    let (device_id, service) = service_acl_target(&app, &principal, &request).await?;
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    match workspace
        .revoke_service(
            &principal,
            &device_id,
            service.as_str(),
            &app.data,
            (app.now)(),
            &app.audit,
        )
        .await
    {
        Ok(_) => {
            *lock(&app.workspace) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => Err(app
            .deny(None, ApiError::forbidden("workspace_policy_denied"))
            .await),
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-console: the service grant was not persisted: {source}");
            Err(app
                .deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await)
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ShareRequest {
    peer: String,
    device_id: String,
    service: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ShareRevokeRequest {
    id: String,
}

/// The peer workspace a share names: a canonical id that is not this workspace.
fn share_peer(app: &AppState, value: &str) -> Result<WorkspaceId, ApiError> {
    match WorkspaceId::from_hex(value) {
        Some(peer) if peer != app.workspace_id() => Ok(peer),
        // A malformed id and a share to oneself are the same refusal: neither names a peer.
        _ => Err(ApiError::bad_request("invalid_peer")),
    }
}

/// `POST /workspace/shares`: an admin records one explicit cross-workspace share. It is the only
/// way a foreign workspace is admitted, and it admits exactly one service.
pub(super) async fn share_workspace_service(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<ShareRequest>,
) -> Result<Json<WorkspaceView>, ApiError> {
    let principal = admin_principal(&app, &session).await?;
    let peer = match share_peer(&app, &request.peer) {
        Ok(peer) => peer,
        Err(error) => return Err(app.deny(None, error).await),
    };
    let (device_id, service) = service_acl_target(
        &app,
        &principal,
        &ServiceAclRequest {
            device_id: request.device_id,
            service: request.service,
        },
    )
    .await?;
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    let already = workspace.shares.iter().any(|share| {
        share.peer == peer && share.device_id == device_id && share.service == service.as_str()
    });
    if workspace.shares.len() >= MAX_WORKSPACE_SHARES && !already {
        return Err(app
            .deny(
                Some(&device_id),
                ApiError::bad_request("share_limit_reached"),
            )
            .await);
    }
    match workspace
        .share_service(
            &principal,
            peer,
            &device_id,
            service.as_str(),
            &app.data,
            (app.now)(),
            &app.audit,
        )
        .await
    {
        Ok(_) => {
            *lock(&app.workspace) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => Err(app
            .deny(None, ApiError::forbidden("workspace_policy_denied"))
            .await),
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-console: the share was not persisted: {source}");
            Err(app
                .deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await)
        }
    }
}

/// `POST /workspace/shares/revoke`: an admin revokes one share by its opaque id.
pub(super) async fn revoke_workspace_share(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<ShareRevokeRequest>,
) -> Result<Json<WorkspaceView>, ApiError> {
    let principal = admin_principal(&app, &session).await?;
    if request.id.len() != 16
        || !request
            .id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        return Err(app
            .deny(None, ApiError::bad_request("invalid_share_id"))
            .await);
    }
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    match workspace
        .revoke_share(&principal, &request.id, &app.data, (app.now)(), &app.audit)
        .await
    {
        Ok(_) => {
            *lock(&app.workspace) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => Err(app
            .deny(None, ApiError::forbidden("workspace_policy_denied"))
            .await),
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-console: the share was not persisted: {source}");
            Err(app
                .deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await)
        }
    }
}

/// The caller of the peer door: the one node a device token names, or an operator session.
pub(super) struct PeerCaller {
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
pub(super) struct PeerResolve {
    service: String,
}

/// `POST /peer/resolve`: one node asks to reach a service another node registered.
///
/// One authentication, one tenancy decision ([`Workspace::admits_service`]), one audit row. The
/// directory resolves the name inside this console's workspace only; the workspace admits the
/// caller by profile and service ACL (same workspace) or by exactly one explicit share (another
/// workspace); the credential's own tool list narrows either. A refusal is a bare wire code - it
/// names no node, no service it did not receive and no workspace.
pub(super) async fn resolve_peer(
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

/// The members list the page reads. Every field is server-derived: no request chooses a role.
#[derive(Serialize)]
pub(super) struct MemberView {
    principal: String,
    role: &'static str,
    joined_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
}

#[derive(Serialize)]
pub(super) struct MembersView {
    members: Vec<MemberView>,
    principals: usize,
}

fn members_view(workspace: &Workspace) -> MembersView {
    MembersView {
        principals: workspace.principal_count(),
        members: workspace
            .effective_members()
            .into_iter()
            .map(|member| MemberView {
                principal: member.principal.as_hex(),
                role: member.role.as_str(),
                joined_at_ms: member.joined_at_ms,
                label: member.label,
            })
            .collect(),
    }
}

/// The flag-off answer for a P3 route: as if it were never registered. Nothing is written.
async fn p3_disabled(app: &AppState) -> ApiError {
    app.deny(None, ApiError::not_found("not_found")).await
}

/// `POST /members/join-codes`: an admin mints a one-time code for a member or operator to join.
/// `admin` is refused: it stays the operator token's gift.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct IssueJoinCode {
    role: String,
}

pub(super) async fn issue_member_join_code(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<IssueJoinCode>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !app.p3_principals {
        return Err(p3_disabled(&app).await);
    }
    let principal = admin_principal(&app, &session).await?;
    let role = match request.role.as_str() {
        "member" => Role::Member,
        "operator" => Role::Operator,
        _ => return Err(app.deny(None, ApiError::bad_request("invalid_role")).await),
    };
    let issued = {
        let mut codes = lock(&app.joins);
        codes.issue((app.now)(), &principal.workspace, role)
    };
    let (code, expires_at_ms) = match issued {
        Ok(issued) => issued,
        Err(JoinIssueError::TooMany) => {
            return Err(app
                .deny(None, ApiError::too_many("join_code_limit_reached"))
                .await)
        }
        Err(JoinIssueError::Storage) => {
            return Err(app
                .deny(None, ApiError::internal_code("join_code_persist_failed"))
                .await)
        }
    };
    app.record(
        "workspace.join_code",
        None,
        StatusCode::OK,
        Some("join-code-issued"),
    )
    .await;
    Ok(Json(serde_json::json!({
        "code": code,
        "expires_at_ms": expires_at_ms,
    })))
}

/// `POST /join`: a bearer code, with no workspace and no prior session. It mints a fresh principal
/// id and one session at the role the code carried; the one audit row is written by `new_session`
/// with `via = join-code` and no principal id.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct JoinWorkspace {
    code: String,
}

pub(super) async fn join_workspace(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<JoinWorkspace>,
) -> Result<Response, ApiError> {
    // CSRF-1 phase 2 (login CSRF): the same source check as `/auth`.
    if sign_in_origin_refused(&headers, app.allowed_origins.as_deref()) {
        return Err(app
            .refuse_as(
                None,
                ApiError::forbidden("csrf_origin_refused"),
                "sign_in_cross_origin",
            )
            .await);
    }
    if !app.p3_principals {
        return Err(p3_disabled(&app).await);
    }
    let workspace = app.workspace();
    let redeemed = {
        let mut codes = lock(&app.joins);
        codes.redeem(&request.code, (app.now)(), &workspace.id)
    };
    let role = match redeemed {
        Ok(role) => role,
        Err(JoinRedeemError::Denied(code)) => {
            return Err(app.deny(None, ApiError::bad_request(code)).await)
        }
        Err(JoinRedeemError::Storage) => {
            return Err(app
                .deny(None, ApiError::internal_code("join_code_persist_failed"))
                .await)
        }
    };
    let member = Member {
        principal: PrincipalId::mint(),
        role,
        joined_at_ms: (app.now)(),
        label: None,
    };
    {
        let mut current = app.workspace();
        if let Err(error) = current.join_member(member.clone(), &app.data) {
            return Err(match error {
                MemberError::Persist(source) => {
                    eprintln!("summrise-console: the join was not persisted: {source}");
                    app.deny(None, ApiError::internal_code("workspace_persist_failed"))
                        .await
                }
                _ => {
                    app.deny(None, ApiError::bad_request("join_code_denied"))
                        .await
                }
            });
        }
        *lock(&app.workspace) = current;
    }
    let (session, token) =
        new_session(&app, "join-code", &workspace.id, role, member.principal).await;
    let mut response = Json(AuthResponse {
        token: hex::encode(&token),
        expires_at_ms: session.expires_at_ms,
    })
    .into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        session_cookie(&token, secure_cookie(&app, &headers)),
    );
    Ok(response)
}

/// `GET /members`: any authenticated member of this workspace reads the members list.
pub(super) async fn list_members(
    State(app): State<AppState>,
    _: OperatorSession,
) -> Result<Json<MembersView>, ApiError> {
    if !app.p3_principals {
        return Err(p3_disabled(&app).await);
    }
    Ok(Json(members_view(&app.workspace())))
}

fn member_target(id: &str) -> Result<PrincipalId, ApiError> {
    PrincipalId::from_hex(id).ok_or_else(|| ApiError::bad_request("invalid_principal_id"))
}

/// Map a member-write refusal to its bare wire code. No id from another workspace is disclosed.
async fn member_refusal(app: &AppState, error: MemberError) -> ApiError {
    match error {
        MemberError::NotAdmin => {
            app.deny(None, ApiError::forbidden("workspace_policy_denied"))
                .await
        }
        MemberError::NoSuchMember => app.deny(None, ApiError::not_found("no_such_member")).await,
        MemberError::OwnerImmutable => app.deny(None, ApiError::forbidden("owner_immutable")).await,
        MemberError::AlreadyJoined => {
            app.deny(None, ApiError::bad_request("already_joined"))
                .await
        }
        MemberError::Persist(source) => {
            eprintln!("summrise-console: the member change was not persisted: {source}");
            app.deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SetMemberRole {
    role: String,
}

/// `POST /members/:id/role`: admin-only. One audited row (the epoch bump), no principal id.
pub(super) async fn set_member_role(
    State(app): State<AppState>,
    session: OperatorSession,
    Path(id): Path<String>,
    Json(request): Json<SetMemberRole>,
) -> Result<Json<MembersView>, ApiError> {
    if !app.p3_principals {
        return Err(p3_disabled(&app).await);
    }
    let target = member_target(&id)?;
    let role = match request.role.as_str() {
        "member" => Role::Member,
        "operator" => Role::Operator,
        "admin" => Role::Admin,
        _ => return Err(app.deny(None, ApiError::bad_request("invalid_role")).await),
    };
    let principal = admin_principal(&app, &session).await?;
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    let workspace_id = workspace.id.to_string();
    match workspace
        .set_member_role(
            &principal,
            &target,
            role,
            &app.data,
            (app.now)(),
            &app.audit,
        )
        .await
    {
        Ok(epoch) => {
            *lock(&app.workspace) = workspace.clone();
            broadcast_epoch(&app, &workspace_id, epoch);
            drop_sessions_for(&app, &target);
            Ok(Json(members_view(&workspace)))
        }
        Err(error) => Err(member_refusal(&app, error).await),
    }
}

/// `POST /members/:id/remove`: admin-only, bumps the epoch and drops that member's sessions.
pub(super) async fn remove_member(
    State(app): State<AppState>,
    session: OperatorSession,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    if !app.p3_principals {
        return Err(p3_disabled(&app).await);
    }
    let target = member_target(&id)?;
    let principal = admin_principal(&app, &session).await?;
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    let workspace_id = workspace.id.to_string();
    match workspace
        .remove_member(&principal, &target, &app.data, (app.now)(), &app.audit)
        .await
    {
        Ok(epoch) => {
            *lock(&app.workspace) = workspace;
            broadcast_epoch(&app, &workspace_id, epoch);
            drop_sessions_for(&app, &target);
            Ok(StatusCode::NO_CONTENT)
        }
        Err(error) => Err(member_refusal(&app, error).await),
    }
}

/// The one revocation mechanism: a member's old sessions stop being credentials. No audit row here -
/// the epoch row written by the member change is the only row.
fn drop_sessions_for(app: &AppState, target: &PrincipalId) {
    let mut sessions = lock(&app.sessions);
    sessions.retain(|session| session.principal != *target);
    if let Err(error) = crate::auth::save_sessions(&app.data, &sessions) {
        eprintln!("summrise-console: the dropped sessions could not be persisted: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::super::workspace;
    use super::*;

    use axum::http::HeaderValue;

    use crate::auth::Session;

    use super::super::middleware::not_found;
    use super::super::session::hash_of;
    use crate::ACCESS_HEADER;
    use axum::body::Body;
    use axum::http::{header, Request};
    use ed25519_dalek::{Signer, SigningKey};
    use futures_util::{SinkExt, StreamExt};
    use serde_json::{json, Value};
    use sha2::{Digest, Sha256};
    use std::fs;
    use std::path::Path;
    use std::sync::atomic::Ordering;
    use std::sync::Mutex;
    use summrise_protocol::enrollment::EnrollmentEnvelope;
    use tokio_tungstenite::tungstenite::Message as WsMessage;
    use tower::ServiceExt;

    use super::super::workspace_test_support::*;

    /// The workspace write guard is a role AND a workspace check, driven through the real guard
    /// and the real audit: a member or operator of this workspace and an admin of another are all
    /// refused `workspace_policy_denied`, and each refusal is a `denied` audit row.
    #[tokio::test]
    async fn a_non_admin_workspace_write_is_refused_and_audited() {
        let console = super::super::ops_http_tests::real_console();
        let app = console.inner.clone();
        let here = app.workspace_id();

        assert!(
            workspace::require_admin(&app, &Principal::admin(here))
                .await
                .is_ok(),
            "this workspace's admin may write"
        );

        for principal in [
            Principal::member(here),
            Principal::operator(here),
            Principal::admin(Workspace::fixture(0x22).id),
            Principal::operator(Workspace::fixture(0x22).id),
        ] {
            let refusal = workspace::require_admin(&app, &principal)
                .await
                .expect_err("only this workspace's admin may write");
            assert_eq!(refusal.code, "workspace_policy_denied");
            assert_eq!(refusal.status, StatusCode::FORBIDDEN);
        }

        let rows = app.audit.newest(4).await;
        assert_eq!(rows.len(), 4, "one denied row per refusal: {rows:?}");
        for row in rows {
            assert_eq!(row["kind"], "denied");
            assert_eq!(row["detail"], "workspace_policy_denied");
        }
    }

    /// The service guard is the lower rung: an operator may call, a member may not, and a foreign
    /// operator is refused by workspace first. Its refusal is audited like the admin guard's.
    #[tokio::test]
    async fn an_operator_calls_services_but_a_member_is_refused_and_audited() {
        let console = super::super::ops_http_tests::real_console();
        let app = console.inner.clone();
        let here = app.workspace_id();

        for principal in [Principal::operator(here), Principal::admin(here)] {
            assert!(
                workspace::require_operator(&app, &principal).await.is_ok(),
                "{principal:?} may call"
            );
        }
        for principal in [
            Principal::member(here),
            Principal::operator(Workspace::fixture(0x22).id),
        ] {
            let refusal = workspace::require_operator(&app, &principal)
                .await
                .expect_err("a member and a foreign operator may not call");
            assert_eq!(refusal.code, "operator_required");
            assert_eq!(refusal.status, StatusCode::FORBIDDEN);
        }

        let rows = app.audit.newest(2).await;
        assert_eq!(rows.len(), 2, "one denied row per refusal: {rows:?}");
        for row in rows {
            assert_eq!(row["kind"], "denied");
            assert_eq!(row["detail"], "operator_required");
        }
    }

    /// A token's role claim is its ceiling at the MCP door: a member token is refused with its own
    /// detail, while operator, admin and legacy (no claim) tokens are admitted as before.
    #[tokio::test]
    async fn a_member_token_cannot_call_a_service_but_operator_and_legacy_tokens_can() {
        use crate::tokens::{Draft, TokenScope};

        let console = super::super::ops_http_tests::real_console();
        let app = console.inner.clone();
        let here = app.workspace_id();
        let mint = |role: Option<Role>| {
            let draft = Draft {
                name: "door".to_owned(),
                scope: TokenScope::Device("ab".repeat(32)),
                tools: vec!["files.read".to_owned()],
                advertised_tools: std::collections::BTreeSet::new(),
                allow_destructive: false,
                expires_in_s: None,
                grant_epoch: None,
                role,
            };
            lock(&app.tokens)
                .create_for(draft, |_| true, 1_000, &here)
                .expect("a token is minted")
                .1
        };

        let member = mint(Some(Role::Member));
        assert!(
            matches!(
                live_token(&app, &member),
                Err(TokenRefusal::Unauthenticated("member_api_token"))
            ),
            "a member token may not call a service"
        );

        for secret in [
            mint(Some(Role::Operator)),
            mint(Some(Role::Admin)),
            mint(None),
        ] {
            assert!(
                live_token(&app, &secret).is_ok(),
                "an operator, admin or legacy token calls"
            );
        }
    }

    /// A session's stored role is what its verified principal carries: no route can widen it.
    #[tokio::test]
    async fn a_session_role_reaches_the_principal() {
        let console = super::super::ops_http_tests::real_console();
        let app = console.inner.clone();
        let here = app.workspace_id();
        let secret = [0x5a; 32];
        let headers: HeaderMap = [(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {}", hex::encode(&secret)))
                .expect("a header value"),
        )]
        .into_iter()
        .collect();

        for role in [Role::Member, Role::Operator, Role::Admin] {
            {
                let mut sessions = lock(&app.sessions);
                sessions.clear();
                sessions.push(Session {
                    token_hash: hash_of(&secret),
                    expires_at_ms: 2_000,
                    csrf: [0; 32],
                    workspace: here,
                    role,
                    principal: PrincipalId::OWNER,
                });
            }
            assert_eq!(
                app.operator_from(&headers, None, None)
                    .expect("a session")
                    .role,
                role,
                "the session's role is the principal's role"
            );
        }
    }

    /// **A TYPED PATH LANDS ON THE PAGE IT NAMES; AN API PATH STAYS A 404** (the hundred-and-forty-fourth list). Measured
    /// live 2026-11-12: `GET /activity` answered 404 with an empty body, because this console routes in the hash.
    #[tokio::test]
    async fn a_typed_path_lands_on_its_page_and_an_api_path_stays_a_404() {
        use axum::http::{StatusCode, Uri};

        let typed = not_found(Uri::from_static("/activity")).await;
        assert_eq!(typed.status(), StatusCode::SEE_OTHER);
        assert_eq!(typed.headers().get("location").unwrap(), "/#activity");

        // A nested destination keeps its whole path; nothing is guessed away.
        let nested = not_found(Uri::from_static("/device/abc")).await;
        assert_eq!(nested.headers().get("location").unwrap(), "/#device/abc");

        // The API, the transport and files keep the honest answer.
        for path in [
            "/api/nope",
            "/mcp",
            "/fleet/x/y",
            "/files/a.png",
            "/activity/shot/d/1",
        ] {
            let answer = not_found(Uri::from_static(path)).await;
            assert_eq!(answer.status(), StatusCode::NOT_FOUND, "{path}");
        }
    }

    #[tokio::test]
    async fn the_workspace_read_answers_the_profile_principals_and_grants() {
        let fixture = Fixture::new("policy-read");
        let session = fixture.authenticate().await;
        let (status, body) = send(fixture.app(), get_bearer("/workspace", &session)).await;
        assert_eq!(status, StatusCode::OK, "the member reads: {body}");
        // One principal is the single-owner default, so the profile in force is open with no grants.
        assert_eq!(body["policy"], json!("open"));
        assert_eq!(body["principals"], json!(1));
        assert_eq!(body["granted"], json!([]));
        assert_eq!(body["id"], json!(fixture.workspace_hex()));
    }

    #[tokio::test]
    async fn only_a_session_reaches_the_workspace_routes_never_a_device_token() {
        let fixture = Fixture::new("policy-no-token");
        let (_, channel_token) = fixture.register(&signing_key(DEVICE_A_KEY)).await;

        // A device token is not a workspace credential: it never widens what it may reach.
        let (status, body) = send(fixture.app(), get_bearer("/workspace", &channel_token)).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "a device token reads nothing"
        );
        assert_eq!(body["error"], json!("unauthorized"));

        let (status, body) = send(fixture.app(), get("/workspace")).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "no session, no read");
        assert_eq!(body["error"], json!("unauthorized"));
    }

    #[tokio::test]
    async fn an_admin_sets_the_policy_and_the_change_is_persisted_and_audited() {
        let mut fixture = Fixture::new("policy-set");
        let session = fixture.authenticate().await;
        let (status, body) = send(
            fixture.app(),
            post_json_bearer("/workspace/policy", &session, json!({ "policy": "strict" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "the admin sets: {body}");
        assert_eq!(body["policy"], json!("strict"));
        assert_eq!(stored_workspace(&fixture)["policy"], json!("strict"));

        // The new profile survives a reload and is what the read answers afterwards.
        fixture.reload();
        let session = fixture.authenticate().await;
        let (_, body) = send(fixture.app(), get_bearer("/workspace", &session)).await;
        assert_eq!(body["policy"], json!("strict"));

        let row = audit_lines(&fixture)
            .await
            .into_iter()
            .rev()
            .find(|row| row["kind"] == json!("workspace.policy"))
            .expect("the change is audited");
        assert_eq!(row["actor"], json!("session"));
        assert_eq!(
            row["detail"],
            json!("workspace_policy open -> strict; grants=0")
        );
    }

    #[tokio::test]
    async fn an_operator_session_calls_a_service_but_cannot_administer() {
        let mut fixture = Fixture::new("operator-role");
        let session = fixture.authenticate().await;
        let (device_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;

        // The same session, demoted: the token on disk is unchanged, only its role is.
        fixture.set_session_role("operator");

        for (path, body) in [
            ("/workspace/policy", json!({ "policy": "strict" })),
            (
                "/tokens",
                json!({
                    "name": "an-operator-token",
                    "device_id": device_id,
                    "tools": ["files.read"],
                    "allow_destructive": false,
                }),
            ),
        ] {
            let (status, refusal) =
                send(fixture.app(), post_json_bearer(path, &session, body)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {refusal}");
            assert_eq!(
                refusal["error"],
                json!("workspace_policy_denied"),
                "{path}: an operator does not administer"
            );
        }

        // A service call is the operator's job: asking the console to sign a grant is allowed.
        let (status, granted) = send(
            fixture.app(),
            post_json_bearer(
                "/grants",
                &session,
                json!({ "device_id": device_id, "tools": ["files.read"], "expires_in_s": 60 }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "an operator may call: {granted}");
        assert_eq!(granted["grant"]["device_id"], json!(device_id));

        // A member is below the service rung: the same call is refused and audited.
        fixture.set_session_role("member");
        let (status, refusal) = send(
            fixture.app(),
            post_json_bearer(
                "/grants",
                &session,
                json!({ "device_id": device_id, "tools": ["files.read"], "expires_in_s": 60 }),
            ),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "a member may not call: {refusal}"
        );
        assert_eq!(refusal["error"], json!("operator_required"));
    }

    #[tokio::test]
    async fn an_invalid_policy_is_refused_audited_and_changes_nothing() {
        let fixture = Fixture::new("policy-invalid");
        let session = fixture.authenticate().await;
        for bad in ["STRICT", "closed", ""] {
            let (status, body) = send(
                fixture.app(),
                post_json_bearer("/workspace/policy", &session, json!({ "policy": bad })),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{bad:?}: {body}");
            assert_eq!(body["error"], json!("invalid_policy"), "{bad:?}");
        }
        assert!(
            stored_workspace(&fixture).get("policy").is_none(),
            "nothing set"
        );
        let refusals = audit_lines(&fixture)
            .await
            .into_iter()
            .filter(|row| {
                row["kind"] == json!("denied") && row["detail"] == json!("invalid_policy")
            })
            .count();
        assert_eq!(refusals, 3, "every refusal is audited");
    }

    #[tokio::test]
    async fn a_grant_is_recorded_persisted_and_audited_once() {
        let fixture = Fixture::new("policy-grant");
        let (device_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
        let session = fixture.authenticate().await;
        for _ in 0..2 {
            let (status, body) = send(
                fixture.app(),
                post_json_bearer(
                    "/workspace/grants",
                    &session,
                    json!({ "device_id": device_id }),
                ),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "the admin grants: {body}");
            assert_eq!(body["granted"], json!([device_id]));
        }
        assert_eq!(stored_workspace(&fixture)["granted"], json!([device_id]));

        // One row, not one per repeat: the second grant was already recorded.
        let rows: Vec<Value> = audit_lines(&fixture)
            .await
            .into_iter()
            .filter(|row| row["kind"] == json!("workspace.grant"))
            .collect();
        assert_eq!(rows.len(), 1, "the repeat wrote no second row");
        assert_eq!(rows[0]["device_id"], json!(device_id));
    }

    #[tokio::test]
    async fn a_grant_beyond_the_cap_is_refused_and_audited() {
        let mut fixture = Fixture::new("policy-cap");
        let (device_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
        // Fill the list directly: the cap is a property of the list, and 64 real registrations would
        // only test the registry. 64 is MAX_WORKSPACE_GRANTS in http.rs.
        let path = fixture._dir.join("data").join("workspace.json");
        let mut stored: Value =
            serde_json::from_str(&fs::read_to_string(&path).expect("the workspace file"))
                .expect("JSON");
        stored["granted"] = json!((0..64)
            .map(|index| format!("{index:064x}"))
            .collect::<Vec<_>>());
        write_private(&path, serde_json::to_string(&stored).expect("JSON"));
        fixture.reload();

        let session = fixture.authenticate().await;
        let (status, body) = send(
            fixture.app(),
            post_json_bearer(
                "/workspace/grants",
                &session,
                json!({ "device_id": device_id }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "the cap refuses: {body}");
        assert_eq!(body["error"], json!("grant_limit_reached"));
        assert_eq!(
            stored_workspace(&fixture)["granted"]
                .as_array()
                .unwrap()
                .len(),
            64
        );
        assert!(audit_lines(&fixture)
            .await
            .iter()
            .any(|row| row["kind"] == json!("denied")
                && row["detail"] == json!("grant_limit_reached")));
    }

    #[tokio::test]
    async fn a_grant_of_a_foreign_or_malformed_device_is_refused_without_content() {
        let mut fixture = Fixture::new("policy-grant-foreign");
        let b_id = fixture.seed_device(&workspace_b_hex(), &signing_key(DEVICE_B_KEY), "B desk");
        let session = fixture.authenticate().await;

        // A foreign id is absent from this workspace's registry view, so the read names it no more
        // than it names an id that exists nowhere: the same 404, no workspace and no device.
        let (status, body) = send(
            fixture.app(),
            post_json_bearer("/workspace/grants", &session, json!({ "device_id": b_id })),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "a foreign device: {body}");
        assert_eq!(body["error"], json!("unknown_device"));
        assert!(body.get("device").is_none());

        // Anything that is not a canonical 32-byte hex id is refused before a lookup.
        for bad in ["not-hex", "", &"zz".repeat(32)] {
            let (status, body) = send(
                fixture.app(),
                post_json_bearer("/workspace/grants", &session, json!({ "device_id": bad })),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{bad:?}: {body}");
            assert_eq!(body["error"], json!("invalid_device_id"), "{bad:?}");
        }
        assert!(stored_workspace(&fixture).get("granted").is_none());
    }
    static P3_PRINCIPALS_ONCE: std::sync::Once = std::sync::Once::new();

    /// The flag is read at console load, so set it before a fixture loads one.
    fn enable_principals() {
        P3_PRINCIPALS_ONCE.call_once(|| std::env::set_var("SUMMRISE_P3_PRINCIPALS", "1"));
    }

    fn p3_data(fixture: &Fixture) -> std::path::PathBuf {
        fixture._dir.join("data")
    }

    async fn issue_join_code(fixture: &Fixture, session: &str, role: &str) -> (StatusCode, Value) {
        send(
            fixture.app(),
            post_json_bearer("/members/join-codes", session, json!({ "role": role })),
        )
        .await
    }

    async fn join_with(fixture: &Fixture, code: &str) -> (StatusCode, Value) {
        send(fixture.app(), post_json("/join", json!({ "code": code }))).await
    }

    fn joined_id(members: &Value, role: &str) -> String {
        members["members"]
            .as_array()
            .expect("a member list")
            .iter()
            .find(|member| member["role"] == json!(role))
            .unwrap_or_else(|| panic!("a member with role {role}"))["principal"]
            .as_str()
            .expect("a principal id")
            .to_owned()
    }

    fn grant_body(device_id: &str) -> Value {
        json!({ "device_id": device_id, "tools": ["files.read"], "expires_in_s": 60 })
    }

    #[tokio::test]
    async fn a_joined_principal_gets_its_role_and_a_second_principal_makes_strict_the_default() {
        enable_principals();
        let fixture = Fixture::new("p3-join-role");
        let owner = fixture.authenticate().await;
        let (status, issued) = issue_join_code(&fixture, &owner, "operator").await;
        assert_eq!(status, StatusCode::OK, "a join code: {issued}");
        let code = issued["code"].as_str().expect("a join code").to_owned();
        let (status, joined) = join_with(&fixture, &code).await;
        assert_eq!(status, StatusCode::OK, "the join: {joined}");
        let session = joined["token"].as_str().expect("a session").to_owned();

        let (status, workspace) = send(fixture.app(), get_bearer("/workspace", &session)).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the joined principal reads: {workspace}"
        );
        assert_eq!(
            workspace["policy"],
            json!("strict"),
            "two principals default to strict"
        );
        assert_eq!(workspace["principals"], json!(2));

        let (status, members) = send(fixture.app(), get_bearer("/members", &session)).await;
        assert_eq!(status, StatusCode::OK, "members: {members}");
        let list = members["members"].as_array().expect("a member list");
        assert_eq!(list.len(), 2, "the owner and the joined principal");
        let operator = list
            .iter()
            .find(|member| member["role"] == json!("operator"))
            .expect("the joined operator");
        let id = operator["principal"]
            .as_str()
            .expect("a principal id")
            .to_owned();
        assert_eq!(id.len(), 32, "a principal id is 16 bytes of hex");
        assert_ne!(id, "00".repeat(16), "a joined principal is not the owner");

        let (status, refusal) = join_with(&fixture, &code).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "a code is one-time: {refusal}"
        );
        assert_eq!(refusal["error"], json!("join_code_denied"));
    }

    #[tokio::test]
    async fn the_owner_session_without_a_principal_id_reads_as_owner() {
        enable_principals();
        let mut fixture = Fixture::new("p3-legacy-session");
        let session = fixture.authenticate().await;
        let path = p3_data(&fixture).join("sessions.json");
        let mut rows: Vec<Value> =
            serde_json::from_slice(&fs::read(&path).expect("the sessions")).expect("session JSON");
        for row in &mut rows {
            row.as_object_mut()
                .expect("a session row")
                .remove("principal");
        }
        write_private(
            &path,
            serde_json::to_string(&rows).expect("the rows serialize"),
        );
        fixture.reload();

        let (status, members) = send(fixture.app(), get_bearer("/members", &session)).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "a legacy session still reads: {members}"
        );
        let list = members["members"].as_array().expect("a member list");
        assert_eq!(list.len(), 1, "one owner");
        assert_eq!(list[0]["principal"], json!("00".repeat(16)));
        assert_eq!(list[0]["role"], json!("admin"));
    }

    #[tokio::test]
    async fn a_join_code_from_another_workspace_is_refused_with_a_bare_code_and_stays_unspent() {
        enable_principals();
        let issuer = Fixture::new("p3-join-issuer");
        let owner = issuer.authenticate().await;
        let (status, issued) = issue_join_code(&issuer, &owner, "member").await;
        assert_eq!(status, StatusCode::OK, "issued: {issued}");
        let code = issued["code"].as_str().expect("a join code").to_owned();

        let mut other = Fixture::new("p3-join-other");
        let bytes = fs::read(p3_data(&issuer).join("join-codes.json")).expect("the issuer's codes");
        write_private(
            &p3_data(&other).join("join-codes.json"),
            String::from_utf8(bytes).expect("code JSON"),
        );
        other.reload();

        let (status, refusal) = join_with(&other, &code).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "a foreign code: {refusal}");
        assert_eq!(refusal["error"], json!("join_code_denied"));
        assert!(
            !refusal.to_string().contains(&issuer.workspace_hex())
                && !refusal.to_string().contains(&other.workspace_hex()),
            "the answer names no workspace"
        );

        // The refusal never spent it: its real workspace can still join with the same code.
        let (status, joined) = join_with(&issuer, &code).await;
        assert_eq!(status, StatusCode::OK, "still unspent: {joined}");
    }

    #[tokio::test]
    async fn a_member_cannot_call_a_service_or_change_policy_but_an_operator_calls_and_an_admin_administers(
    ) {
        enable_principals();
        let fixture = Fixture::new("p3-role-bounds");
        let admin = fixture.authenticate().await;
        let (device_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;

        let (_, issued) = issue_join_code(&fixture, &admin, "member").await;
        let (_, joined) = join_with(&fixture, issued["code"].as_str().unwrap()).await;
        let member = joined["token"].as_str().unwrap().to_owned();
        let (_, issued) = issue_join_code(&fixture, &admin, "operator").await;
        let (_, joined) = join_with(&fixture, issued["code"].as_str().unwrap()).await;
        let operator = joined["token"].as_str().unwrap().to_owned();

        // A member reads the console but reaches neither rung.
        let (status, _) = send(fixture.app(), get_bearer("/workspace", &member)).await;
        assert_eq!(status, StatusCode::OK, "a member sees the workspace");
        for (path, body, expected) in [
            ("/grants", grant_body(&device_id), "operator_required"),
            (
                "/workspace/policy",
                json!({ "policy": "strict" }),
                "workspace_policy_denied",
            ),
        ] {
            let (status, refusal) =
                send(fixture.app(), post_json_bearer(path, &member, body)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {refusal}");
            assert_eq!(refusal["error"], json!(expected), "{path}");
        }

        // An operator calls a service but does not administer.
        let (status, granted) = send(
            fixture.app(),
            post_json_bearer("/grants", &operator, grant_body(&device_id)),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "an operator calls: {granted}");
        let (status, refusal) = send(
            fixture.app(),
            post_json_bearer(
                "/workspace/policy",
                &operator,
                json!({ "policy": "strict" }),
            ),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "an operator does not administer: {refusal}"
        );
        assert_eq!(refusal["error"], json!("workspace_policy_denied"));

        // An admin administers.
        let (status, changed) = send(
            fixture.app(),
            post_json_bearer("/workspace/policy", &admin, json!({ "policy": "strict" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "an admin administers: {changed}");
    }

    #[tokio::test]
    async fn removing_a_member_bumps_the_epoch_and_drops_their_sessions() {
        enable_principals();
        let fixture = Fixture::new("p3-remove");
        let admin = fixture.authenticate().await;
        let (_, issued) = issue_join_code(&fixture, &admin, "operator").await;
        let (_, joined) = join_with(&fixture, issued["code"].as_str().unwrap()).await;
        let joined_session = joined["token"].as_str().unwrap().to_owned();
        let (_, members) = send(fixture.app(), get_bearer("/members", &admin)).await;
        let id = joined_id(&members, "operator");

        let before = stored_workspace(&fixture)["grant_epoch"].as_u64().unwrap();
        let (status, body) = send(
            fixture.app(),
            post_json_bearer(&format!("/members/{id}/remove"), &admin, json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "the removal: {body}");
        assert_eq!(
            stored_workspace(&fixture)["grant_epoch"],
            json!(before + 1),
            "the existing epoch is the revocation mechanism"
        );
        let (status, refusal) =
            send(fixture.app(), get_bearer("/workspace", &joined_session)).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "their session is gone: {refusal}"
        );
        let (_, members) = send(fixture.app(), get_bearer("/members", &admin)).await;
        assert_eq!(
            members["members"].as_array().unwrap().len(),
            1,
            "only the owner remains"
        );

        let rows = audit_lines(&fixture).await;
        let epoch_rows: Vec<&Value> = rows
            .iter()
            .filter(|row| row["kind"] == json!("workspace.epoch"))
            .collect();
        assert_eq!(
            epoch_rows.len(),
            1,
            "the epoch row is the only row for the change"
        );
        assert!(
            !epoch_rows[0].to_string().contains(&id),
            "no principal id in the row"
        );
    }

    #[tokio::test]
    async fn a_role_change_is_audited_once_and_carries_no_principal_id() {
        enable_principals();
        let fixture = Fixture::new("p3-role-change");
        let admin = fixture.authenticate().await;
        let _ = fixture.register(&signing_key(DEVICE_A_KEY)).await;
        let (_, issued) = issue_join_code(&fixture, &admin, "member").await;
        let (_, joined) = join_with(&fixture, issued["code"].as_str().unwrap()).await;
        let session = joined["token"].as_str().unwrap().to_owned();
        let (_, members) = send(fixture.app(), get_bearer("/members", &admin)).await;
        let id = joined_id(&members, "member");

        let before = stored_workspace(&fixture)["grant_epoch"].as_u64().unwrap();
        let (status, changed) = send(
            fixture.app(),
            post_json_bearer(
                &format!("/members/{id}/role"),
                &admin,
                json!({ "role": "operator" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "the role change: {changed}");
        assert_eq!(stored_workspace(&fixture)["grant_epoch"], json!(before + 1));
        let (_, members) = send(fixture.app(), get_bearer("/members", &admin)).await;
        assert_eq!(joined_id(&members, "operator"), id, "the role is persisted");

        // One revocation mechanism for every member change: the epoch moves and that member's old
        // sessions are gone; an admin re-issues a join code to let them back in at the new role.
        let (status, refusal) = send(fixture.app(), get_bearer("/workspace", &session)).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "their old session is gone: {refusal}"
        );

        let rows = audit_lines(&fixture).await;
        let epoch_rows: Vec<&Value> = rows
            .iter()
            .filter(|row| row["kind"] == json!("workspace.epoch"))
            .collect();
        assert_eq!(epoch_rows.len(), 1, "one audited row for the change");
        assert!(
            !epoch_rows[0].to_string().contains(&id),
            "no principal id in the row"
        );
        assert!(
            !epoch_rows[0].to_string().contains(&fixture.workspace_hex()),
            "no workspace id in the row"
        );
    }

    #[tokio::test]
    async fn a_legacy_workspace_file_reads_as_one_admin_member_and_is_not_rewritten_on_load() {
        enable_principals();
        let mut fixture = Fixture::new("p3-legacy-workspace");
        let session = fixture.authenticate().await;
        let path = p3_data(&fixture).join("workspace.json");
        let legacy = format!(
            "{{\"id\":\"{}\",\"name\":\"Local\",\"principals\":1,\"granted\":[],\"grant_epoch\":1}}",
            fixture.workspace_hex()
        );
        fs::write(&path, &legacy).expect("a legacy workspace file");
        let before = fs::read(&path).expect("the file before load");
        fixture.reload();

        let (status, members) = send(fixture.app(), get_bearer("/members", &session)).await;
        assert_eq!(status, StatusCode::OK, "legacy members: {members}");
        let list = members["members"].as_array().expect("a member list");
        assert_eq!(list.len(), 1, "one owner admin");
        assert_eq!(list[0]["principal"], json!("00".repeat(16)));
        assert_eq!(list[0]["role"], json!("admin"));
        assert_eq!(
            fs::read(&path).expect("the file after load"),
            before,
            "load never rewrites it"
        );
    }
    // ---- P3-2: the console mints the signed (workspace, node, peer key) credential ----

    /// `SUMMRISE_P3_CLAIMS` is process-wide. The tests that flip it hold this lock for the whole
    /// request window and clear it on drop, so neither a passing nor a failed assertion can leak it.
    static CLAIMS_ENV_LOCK: Mutex<()> = Mutex::new(());

    struct ClaimsEnv {
        _guard: ClaimsEnvGuard,
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    struct ClaimsEnvGuard;

    impl Drop for ClaimsEnvGuard {
        fn drop(&mut self) {
            std::env::remove_var("SUMMRISE_P3_CLAIMS");
        }
    }

    fn claims_env(value: Option<&str>) -> ClaimsEnv {
        let lock = CLAIMS_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match value {
            Some(value) => std::env::set_var("SUMMRISE_P3_CLAIMS", value),
            None => std::env::remove_var("SUMMRISE_P3_CLAIMS"),
        }
        ClaimsEnv {
            _guard: ClaimsEnvGuard,
            _lock: lock,
        }
    }

    /// Register with one code and return the whole response body, not just `(id, token)`.
    async fn register_body(fixture: &Fixture, key: &SigningKey) -> Value {
        let session = fixture.authenticate().await;
        let code = fixture.enroll(&session).await;
        let (status, body) = fixture
            .register_with_code(key, &code, fixture.now_ms())
            .await;
        assert_eq!(status, StatusCode::OK, "register: {body}");
        body
    }

    #[tokio::test]
    async fn a_registration_answers_with_a_credential_the_device_key_verifies() {
        let _env = claims_env(Some("1"));
        let fixture = Fixture::new("p3-2-mint");
        let key = signing_key(DEVICE_A_KEY);

        let body = register_body(&fixture, &key).await;
        let envelope: EnrollmentEnvelope = serde_json::from_value(
            body.get("enrollment")
                .expect("the flag adds one credential member")
                .clone(),
        )
        .expect("the credential is the v1 envelope");

        let id = public_hex(&key);
        assert_eq!(envelope.enrollment.v, 1);
        assert_eq!(envelope.enrollment.workspace, fixture.workspace_hex());
        assert_eq!(envelope.enrollment.node, id);
        assert_eq!(envelope.enrollment.peer_key, id);
        assert_eq!(envelope.enrollment.grant_epoch, 1);
        assert_eq!(envelope.enrollment.issued_at_ms, START_MS);

        // The key the device pins at build time is this console's grant key: verify with that key,
        // with no trusted field from the response other than the three facts under test.
        let grant_key = SigningKey::from_bytes(&GRANT_SEED);
        crate::verify_enrollment(
            &grant_key.verifying_key(),
            &envelope,
            &fixture.workspace_hex(),
            &id,
        )
        .expect("the device key verifies the signed triple");
    }

    #[tokio::test]
    async fn the_flag_off_registration_response_is_byte_identical() {
        let _env = claims_env(None);
        let fixture = Fixture::new("p3-2-legacy-bytes");
        let key = signing_key(DEVICE_B_KEY);

        let body = register_body(&fixture, &key).await;
        assert!(
            body.get("enrollment").is_none(),
            "flag off adds no member: {body}"
        );
        let expected = serde_json::json!({
            "id": public_hex(&key),
            "public_key": public_hex(&key),
            "registered_at_ms": START_MS,
            "last_seen_ms": START_MS,
            "token": body["token"].as_str().expect("a token"),
        });
        assert_eq!(
            serde_json::to_string(&body).expect("the body serializes"),
            serde_json::to_string(&expected).expect("the legacy shape serializes"),
            "the flag-off response is today's bytes, in today's field order"
        );
    }

    #[tokio::test]
    async fn the_credential_never_reaches_the_audit() {
        let _env = claims_env(Some("1"));
        let fixture = Fixture::new("p3-2-audit");
        let key = signing_key(DEVICE_A_KEY);

        let body = register_body(&fixture, &key).await;
        let signature = body["enrollment"]["signature"]
            .as_str()
            .expect("a signature")
            .to_owned();
        let rows = audit_lines(&fixture).await;
        let audit = serde_json::to_string(&rows).expect("the audit serializes");
        assert!(
            rows.iter().all(|row| row.get("enrollment").is_none()),
            "no row carries the credential member: {audit}"
        );
        assert!(!audit.contains(&signature), "no signature: {audit}");
        assert!(
            !audit.contains(&fixture.workspace_hex()),
            "no workspace id in a caller-facing row: {audit}"
        );
    }

    /// G8 mixed fleet: a 2.0.47 device reads the flag-on registration answer with its own
    /// `{id, token}` reader (`parse_enrollment`, 2.0.47 `device/device/src/console.rs:276-300`).
    /// The credential member is unknown to it, and serde ignores an unknown member, so enrollment
    /// proceeds with exactly the id and token it used before.
    #[tokio::test]
    async fn an_old_device_reads_the_credential_registration_response() {
        let _env = claims_env(Some("1"));
        let fixture = Fixture::new("p3-2-old-reader");
        let key = signing_key(DEVICE_A_KEY);
        let body = register_body(&fixture, &key).await;
        assert!(
            body.get("enrollment").is_some(),
            "the flag adds the credential member: {body}"
        );

        #[derive(serde::Deserialize)]
        struct Enrollment2047 {
            id: String,
            token: String,
        }
        let old: Enrollment2047 = serde_json::from_value(body.clone())
            .expect("the 2.0.47 {id, token} reader accepts the answer");
        assert_eq!(old.id, public_hex(&key));
        assert_eq!(
            Some(old.token.as_str()),
            body["token"].as_str(),
            "the old device keeps the token it was given"
        );
    }

    // --------------------------------------------------------------------------------------------
    // C1-2: the console mints the portable principal assertion (the brief's eight tests, RED first).
    // --------------------------------------------------------------------------------------------

    /// `SUMMRISE_C1_ASSERTIONS` is process-wide and read once at console load. Every test below holds
    /// this lock for its whole fixture lifetime, so two tests never load consoles under two values.
    static C1_ENV_LOCK: Mutex<()> = Mutex::new(());

    struct C1Env {
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    impl Drop for C1Env {
        fn drop(&mut self) {
            std::env::remove_var("SUMMRISE_C1_ASSERTIONS");
        }
    }

    /// Set (or clear) the mint flag before a fixture loads, and restore it on drop.
    fn c1_assertions(on: bool) -> C1Env {
        let lock = C1_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if on {
            std::env::set_var("SUMMRISE_C1_ASSERTIONS", "1");
        } else {
            std::env::remove_var("SUMMRISE_C1_ASSERTIONS");
        }
        C1Env { _lock: lock }
    }

    /// The client half of a holder proof: its public key is the only part the assertion carries.
    fn holder_key() -> SigningKey {
        signing_key(0x77)
    }

    fn mint_request(holder: &str, audience: &str, ttl_ms: Option<u64>) -> Value {
        let mut body = json!({ "holder": holder, "audience": audience });
        if let Some(ttl) = ttl_ms {
            body["ttl_ms"] = json!(ttl);
        }
        body
    }

    async fn mint(fixture: &Fixture, credential: &str, body: Value) -> (StatusCode, Value) {
        send(
            fixture.app(),
            post_json_bearer("/principal/assertion", credential, body),
        )
        .await
    }

    fn unhex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| {
                u8::from_str_radix(&text[index..index + 2], 16)
                    .expect("the fixture writes lowercase hex")
            })
            .collect()
    }

    /// The envelope, read back through the wire's own validator and checked against the root key.
    ///
    /// Every grammar rule is re-applied by `AssertionEnvelope::from_value`; verifying here with the
    /// console's grant key proves the mint used the one trust root a device already pins.
    fn verified_assertion(body: &Value) -> summrise_protocol::AssertionEnvelope {
        let envelope = summrise_protocol::AssertionEnvelope::from_value(body)
            .expect("a v1 assertion envelope");
        let grant_key = SigningKey::from_bytes(&GRANT_SEED);
        let signature = ed25519_dalek::Signature::from_slice(&unhex(&envelope.signature))
            .expect("a 64-byte signature");
        grant_key
            .verifying_key()
            .verify_strict(
                envelope.assertion.canonical_message().as_bytes(),
                &signature,
            )
            .expect("the workspace root signed these claims");
        envelope
    }

    #[tokio::test]
    async fn a_session_principal_gets_a_signed_assertion_for_its_workspace() {
        let _env = c1_assertions(true);
        let fixture = Fixture::new("c1-session-mint");
        let session = fixture.authenticate().await;
        let holder = public_hex(&holder_key());

        let (status, body) =
            mint(&fixture, &session, mint_request(&holder, "workspace", None)).await;
        assert_eq!(status, StatusCode::OK, "mint: {body}");
        let claims = verified_assertion(&body).assertion;

        use summrise_protocol::principal::{Policy, Role};
        assert_eq!(claims.v, 1);
        assert_eq!(claims.workspace, fixture.workspace_hex());
        assert_eq!(
            claims.principal,
            "00".repeat(16),
            "the operator session is the owner principal"
        );
        assert_eq!(claims.role, Role::Admin);
        assert_eq!(
            claims.policy,
            Policy::Open,
            "one principal defaults to open"
        );
        assert_eq!(claims.grant_epoch, 1);
        assert_eq!(claims.audience, summrise_protocol::Audience::Workspace);
        assert_eq!(claims.holder, holder);
        assert_eq!(claims.issued_at_ms, fixture.now_ms());
        assert_eq!(
            claims.expires_at_ms,
            fixture.now_ms() + 5 * 60 * 1000,
            "the default lives five minutes, the epoch credential max's own scale"
        );
        assert_eq!(claims.nonce.len(), 32, "a fresh correlation nonce");
        assert!(
            claims.services.is_none(),
            "a session has no token tool list to project"
        );
        assert!(!claims.allow_destructive, "consent is never a default");
    }

    #[tokio::test]
    async fn a_member_assertion_names_member_and_an_operator_names_operator() {
        enable_principals();
        let _env = c1_assertions(true);
        let fixture = Fixture::new("c1-roles");
        let admin = fixture.authenticate().await;

        let (_, operator_code) = issue_join_code(&fixture, &admin, "operator").await;
        let (_, operator) = join_with(&fixture, operator_code["code"].as_str().unwrap()).await;
        let operator_session = operator["token"].as_str().unwrap().to_owned();
        let (_, member_code) = issue_join_code(&fixture, &admin, "member").await;
        let (_, member) = join_with(&fixture, member_code["code"].as_str().unwrap()).await;
        let member_session = member["token"].as_str().unwrap().to_owned();

        // Two principals make strict the default; the owner re-opens it so a workspace audience is
        // mintable and this test reads the role claim rather than the policy refusal.
        let (status, _) = send(
            fixture.app(),
            post_json_bearer("/workspace/policy", &admin, json!({ "policy": "open" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        use summrise_protocol::principal::Role;
        let holder = public_hex(&holder_key());
        let (status, body) = mint(
            &fixture,
            &operator_session,
            mint_request(&holder, "workspace", None),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "operator mint: {body}");
        assert_eq!(verified_assertion(&body).assertion.role, Role::Operator);

        let (status, body) = mint(
            &fixture,
            &member_session,
            mint_request(&holder, "workspace", None),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "member mint: {body}");
        let claims = verified_assertion(&body).assertion;
        assert_eq!(claims.role, Role::Member);
        // The principal claim is the joined member's own id, never the owner's.
        let (_, members) = send(fixture.app(), get_bearer("/members", &admin)).await;
        assert_eq!(claims.principal, joined_id(&members, "member"));
    }

    #[tokio::test]
    async fn the_assertion_carries_the_current_grant_epoch_and_policy() {
        let _env = c1_assertions(true);
        let mut fixture = Fixture::new("c1-epoch-policy");
        let session = fixture.authenticate().await;
        let (status, _) = send(
            fixture.app(),
            post_json_bearer("/workspace/policy", &session, json!({ "policy": "strict" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        // A later revocation moved the epoch: the persisted workspace is the state the mint reads.
        let path = fixture._dir.join("data").join("workspace.json");
        let mut stored: Value = serde_json::from_slice(&fs::read(&path).expect("the workspace"))
            .expect("workspace JSON");
        stored["grant_epoch"] = json!(7);
        write_private(
            &path,
            serde_json::to_string(&stored).expect("the workspace serializes"),
        );
        fixture.reload();

        let (device_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
        let (status, _) = send(
            fixture.app(),
            post_json_bearer(
                "/workspace/grants",
                &session,
                json!({ "device_id": device_id }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let holder = public_hex(&holder_key());
        let (status, body) = mint(
            &fixture,
            &session,
            mint_request(&holder, &format!("device:{device_id}"), None),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "strict device mint: {body}");
        let claims = verified_assertion(&body).assertion;
        assert_eq!(claims.grant_epoch, 7, "the epoch in force at mint");
        assert_eq!(
            claims.policy,
            summrise_protocol::principal::Policy::Strict,
            "the profile in force at mint"
        );
        assert_eq!(
            claims.audience,
            summrise_protocol::Audience::Device(device_id)
        );
    }

    /// The mint's certificate delivery: no subkey means no header (the old response exactly); a
    /// subkey means the header carries the root-signed certificate and nothing private.
    #[tokio::test]
    async fn the_mint_reports_the_subkey_certificate_in_a_header_only_when_one_signed() {
        let _env = c1_assertions(true);
        let holder = public_hex(&holder_key());

        // The root path: no header, and the body is the envelope the route always returned.
        let fixture = Fixture::new("c1-mint-no-subkey");
        let session = fixture.authenticate().await;
        let (status, headers, body) = send_with_headers(
            fixture.app(),
            post_json_bearer(
                "/principal/assertion",
                &session,
                mint_request(&holder, "workspace", None),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(
            headers.get("x-summrise-subkey").is_none(),
            "no subkey, no header"
        );
        verified_assertion(&body);

        // The subkey path: the same body shape, plus the certificate.
        let mut fixture = Fixture::new("c1-mint-subkey");
        fixture.with_subkey();
        let session = fixture.authenticate().await;
        let (status, headers, body) = send_with_headers(
            fixture.app(),
            post_json_bearer(
                "/principal/assertion",
                &session,
                mint_request(&holder, "workspace", None),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let envelope = summrise_protocol::AssertionEnvelope::from_value(&body)
            .expect("a v1 assertion envelope");
        let raw = headers
            .get("x-summrise-subkey")
            .expect("the certificate header")
            .to_str()
            .expect("the certificate JSON is ASCII");
        let certificate = summrise_protocol::SubkeyCertificate::from_value(
            &serde_json::from_str(raw).expect("the header is the certificate JSON"),
        )
        .expect("a certificate");
        let subkey = certificate
            .verify_chain(
                &SigningKey::from_bytes(&GRANT_SEED).verifying_key(),
                0,
                envelope.assertion.grant_epoch,
                START_MS,
            )
            .expect("the chain verifies against the pinned root");
        assert_eq!(subkey, SigningKey::from_bytes(&SUBKEY_SEED).verifying_key());
        // The assertion is signed by the chained subkey, not by the root.
        let signature = ed25519_dalek::Signature::from_slice(&unhex(&envelope.signature))
            .expect("a 64-byte signature");
        subkey
            .verify_strict(
                envelope.assertion.canonical_message().as_bytes(),
                &signature,
            )
            .expect("the subkey signed");
        assert!(
            SigningKey::from_bytes(&GRANT_SEED)
                .verifying_key()
                .verify_strict(
                    envelope.assertion.canonical_message().as_bytes(),
                    &signature
                )
                .is_err(),
            "the root did not sign this one"
        );
        // No private fact rides the header: the subkey's seed never appears.
        assert!(
            !raw.contains(&hex(&SUBKEY_SEED)),
            "the seed never leaves its file"
        );
    }

    #[tokio::test]
    async fn a_holder_key_is_required_and_a_malformed_one_is_refused() {
        let _env = c1_assertions(true);
        let fixture = Fixture::new("c1-holder");
        let session = fixture.authenticate().await;

        // Required: a mint with no holder could never be proven by anyone.
        let (status, _) = send(
            fixture.app(),
            post_json_bearer(
                "/principal/assertion",
                &session,
                json!({ "audience": "workspace" }),
            ),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "the body cannot describe a mint without the key it is for"
        );

        // Uppercase, short and a 32-byte value that is not an Ed25519 point (y = 2 has no x) are
        // each not a holder key; each refusal is the same closed, fieldless code and names nothing
        // the caller sent.
        for holder in [
            public_hex(&holder_key()).to_uppercase(),
            "ab".repeat(16),
            format!("02{}", "00".repeat(31)),
        ] {
            let (status, body) =
                mint(&fixture, &session, mint_request(&holder, "workspace", None)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "holder {holder}: {body}");
            assert_eq!(body["error"], json!("invalid_holder"));
            assert_eq!(body.as_object().map(|object| object.len()), Some(1));
        }
    }

    #[tokio::test]
    async fn the_flag_off_route_is_not_registered() {
        let _env = c1_assertions(false);
        let fixture = Fixture::new("c1-flag-off");
        let session = fixture.authenticate().await;
        let holder = public_hex(&holder_key());

        let (status, body) =
            mint(&fixture, &session, mint_request(&holder, "workspace", None)).await;
        // The path is not a route at all: it falls to the console's page-shaped fallback, which is the
        // same answer any unknown page path gets. What matters is that it is not a mint.
        assert_eq!(
            status,
            StatusCode::SEE_OTHER,
            "the flag off mounts nothing: {body}"
        );
        assert_ne!(body["assertion"], json!({}), "no assertion is minted");
        // Not merely a handler answering 404: a registered POST would answer 405 to this probe and
        // name POST in Allow, so this proves the path is absent from the router.
        let request = Request::builder()
            .uri("/principal/assertion")
            .method("PUT")
            .body(Body::empty())
            .expect("a request");
        let response = fixture
            .app()
            .oneshot(request)
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert!(response.headers().get(header::ALLOW).is_none());
    }

    #[tokio::test]
    async fn a_strict_workspace_mints_only_a_granted_device_audience() {
        let _env = c1_assertions(true);
        let fixture = Fixture::new("c1-strict");
        let session = fixture.authenticate().await;
        let (device_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
        let holder = public_hex(&holder_key());

        // Open: the workspace audience is mintable.
        let (status, body) =
            mint(&fixture, &session, mint_request(&holder, "workspace", None)).await;
        assert_eq!(status, StatusCode::OK, "{body}");

        let (status, _) = send(
            fixture.app(),
            post_json_bearer("/workspace/policy", &session, json!({ "policy": "strict" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        // Strict: a workspace-wide assertion is refused at mint, before a device ever sees it.
        let (status, body) =
            mint(&fixture, &session, mint_request(&holder, "workspace", None)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["error"], json!("assertion_policy_denied"));

        // A device audience is minted only for a device this workspace granted.
        let device_audience = format!("device:{device_id}");
        let (status, body) = mint(
            &fixture,
            &session,
            mint_request(&holder, &device_audience, None),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["error"], json!("assertion_policy_denied"));

        let (status, _) = send(
            fixture.app(),
            post_json_bearer(
                "/workspace/grants",
                &session,
                json!({ "device_id": device_id }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, body) = mint(
            &fixture,
            &session,
            mint_request(&holder, &device_audience, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            verified_assertion(&body).assertion.audience,
            summrise_protocol::Audience::Device(device_id)
        );
    }

    #[tokio::test]
    async fn a_token_backed_request_projects_its_services_and_a_session_omits_them() {
        let _env = c1_assertions(true);
        let fixture = Fixture::new("c1-token-services");
        let session = fixture.authenticate().await;
        let (device_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
        let token = fixture.create_device_token(&session, &device_id).await;
        let holder = public_hex(&holder_key());

        // The bearer is a permanent token: its tool list is the assertion's service ceiling.
        let (status, body) = mint(
            &fixture,
            &token,
            mint_request(&holder, &format!("device:{device_id}"), None),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "token mint: {body}");
        let claims = verified_assertion(&body).assertion;
        assert_eq!(
            claims.services,
            Some(vec![
                summrise_protocol::ServiceName::parse("files").expect("a service name")
            ]),
            "the capability of the token's one tool, not a new stored ACL"
        );
        assert_eq!(
            claims.role,
            summrise_protocol::principal::Role::Admin,
            "the record's role claim travels"
        );

        // The same request as the operator's session carries no services claim: nothing narrowed it.
        let (status, body) =
            mint(&fixture, &session, mint_request(&holder, "workspace", None)).await;
        assert_eq!(status, StatusCode::OK, "session mint: {body}");
        assert!(verified_assertion(&body).assertion.services.is_none());
    }

    #[tokio::test]
    async fn the_page_door_dual_reads_assertion_then_cookie() {
        let _env = c1_assertions(true);
        let fixture = Fixture::new("c1-page-dual-read");
        let session = fixture.authenticate().await;
        let holder = public_hex(&holder_key());

        let cookie_request = |body: Value, credential: Option<&str>| {
            let mut builder = Request::builder()
                .uri("/principal/assertion")
                .method("POST")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json")
                // CSRF-1: a cookie-ambient write names its (derived) origin.
                .header(header::HOST, "console.test")
                .header(header::ORIGIN, "http://console.test")
                .header(header::COOKIE, format!("summrise_session={session}"));
            if let Some(value) = credential {
                builder = builder.header("x-summrise-principal-credential", value);
            }
            builder
                .body(Body::from(body.to_string()))
                .expect("a request")
        };

        // No credential member: today's cookie session is the whole path, byte-for-byte.
        let (status, assertion) = send(
            fixture.app(),
            cookie_request(mint_request(&holder, "workspace", None), None),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "cookie fallback: {assertion}");

        // A page's credential is parsed first and bound to the holder the mint names; the console has
        // no pin, so it never treats the claim itself as authority.
        let proof = summrise_protocol::HolderProof {
            v: 1,
            assertion_hash: "00".repeat(32),
            nonce: "11".repeat(16),
            issued_at_ms: fixture.now_ms(),
            target: "page:00112233445566778899aabbccddeeff".to_owned(),
            request_hash: "22".repeat(32),
        };
        let signature = holder_key().sign(proof.canonical_message().as_bytes());
        let credential = json!({
            "assertion": assertion,
            "proof": {
                "proof": proof,
                "signature": hex(&signature.to_bytes()),
            },
        });
        let text = credential.to_string();
        let (status, body) = send(
            fixture.app(),
            cookie_request(mint_request(&holder, "workspace", None), Some(&text)),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "holder matches: {body}");
        assert!(verified_assertion(&body).assertion.holder == holder);

        let other = public_hex(&signing_key(0x88));
        let (status, body) = send(
            fixture.app(),
            cookie_request(mint_request(&other, "workspace", None), Some(&text)),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "bound holder: {body}");
        assert_eq!(body["error"], json!("holder_mismatch"));

        // A bearer record and a credential are two authorities on one request, not a first-wins read.
        let mut both = cookie_request(mint_request(&holder, "workspace", None), Some(&text));
        both.headers_mut().insert(
            header::AUTHORIZATION,
            format!("Bearer {session}").parse().expect("a header value"),
        );
        let (status, body) = send(fixture.app(), both).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "one authority: {body}");
        assert_eq!(body["error"], json!("multiple_authorities"));
    }

    /// C1-6: the holder key a client generates is the key the mint binds, and the proof that client
    /// signs verifies against the assertion's public half - the private key never reaches the console.
    #[tokio::test]
    async fn a_client_holder_key_round_trips_through_the_mint_route() {
        let _env = c1_assertions(true);
        let fixture = Fixture::new("c1-holder-round-trip");
        let session = fixture.authenticate().await;
        let holder = holder_key();
        let holder_hex = public_hex(&holder);

        let (status, body) = mint(
            &fixture,
            &session,
            mint_request(&holder_hex, "workspace", None),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "mint: {body}");
        let envelope = verified_assertion(&body);
        assert_eq!(
            envelope.assertion.holder, holder_hex,
            "the mint names the client's key"
        );

        // The client half: one proof for one page request, signed in memory by the holder key over
        // the hash a peer computes from the envelope it was handed (canonical message, newline,
        // signature hex).
        let mut hasher = Sha256::new();
        hasher.update(envelope.assertion.canonical_message().as_bytes());
        hasher.update(b"\n");
        hasher.update(envelope.signature.as_bytes());
        let assertion_hash = hex(&hasher.finalize());
        let proof = summrise_protocol::HolderProof {
            v: summrise_protocol::PROOF_VERSION,
            assertion_hash,
            nonce: "bb".repeat(16),
            issued_at_ms: fixture.now_ms(),
            target: format!("page:{}", "cc".repeat(16)),
            request_hash: "dd".repeat(32),
        };
        let signature = holder.sign(proof.canonical_message().as_bytes());
        let holder_bytes: [u8; 32] = unhex(&envelope.assertion.holder)
            .try_into()
            .expect("an Ed25519 public key is 32 bytes");
        let verifier = ed25519_dalek::VerifyingKey::from_bytes(&holder_bytes)
            .expect("the minted holder is a curve point");
        verifier
            .verify_strict(proof.canonical_message().as_bytes(), &signature)
            .expect("the assertion's holder verifies the client's proof");
    }

    #[tokio::test]
    async fn an_assertion_is_never_written_to_audit_or_disk() {
        let _env = c1_assertions(true);
        let fixture = Fixture::new("c1-no-persist");
        let session = fixture.authenticate().await;
        let holder = public_hex(&holder_key());
        let (status, body) =
            mint(&fixture, &session, mint_request(&holder, "workspace", None)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let envelope = verified_assertion(&body);
        let signature = envelope.signature.clone();

        // One auth row names the mint by its via and its actor, and carries no principal id, no
        // holder key and no signature.
        let rows = audit_lines(&fixture).await;
        let mint_rows: Vec<&Value> = rows
            .iter()
            .filter(|row| row["kind"] == json!("auth") && row["detail"] == json!("assertion"))
            .collect();
        assert_eq!(mint_rows.len(), 1, "one row for one mint: {rows:?}");
        assert_eq!(
            mint_rows[0]["actor"],
            json!("admin"),
            "the actor is the role label"
        );
        let audit_text = serde_json::to_string(&rows).expect("the audit serializes");
        assert!(
            !audit_text.contains(&signature),
            "no signature in the audit"
        );
        assert!(!audit_text.contains(&holder), "no holder key in the audit");
        assert!(
            !audit_text.contains(&fixture.workspace_hex()),
            "no workspace id in a caller-facing row"
        );

        // Nothing under the data directory holds the credential either: it exists only in the
        // response, so a copy of the disk is not a copy of the assertion.
        fn holds(dir: &Path, needle: &str) -> bool {
            let entries = match fs::read_dir(dir) {
                Ok(entries) => entries,
                Err(_) => return false,
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if holds(&path, needle) {
                        return true;
                    }
                } else if fs::read(&path)
                    .map(|bytes| String::from_utf8_lossy(&bytes).contains(needle))
                    .unwrap_or(false)
                {
                    return true;
                }
            }
            false
        }
        let data = fixture._dir.join("data");
        assert!(!holds(&data, &signature), "the signature is not on disk");
        assert!(!holds(&data, &holder), "the holder key is not on disk");
    }

    #[tokio::test]
    async fn a_ttl_over_the_one_hour_cap_is_refused_and_the_epoch_max_is_minted() {
        let _env = c1_assertions(true);
        let fixture = Fixture::new("c1-ttl");
        let session = fixture.authenticate().await;
        let holder = public_hex(&holder_key());
        let max = summrise_protocol::MAX_ASSERTION_TTL_MS;

        for ttl in [0, max + 1] {
            let (status, body) = mint(
                &fixture,
                &session,
                mint_request(&holder, "workspace", Some(ttl)),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "ttl {ttl}: {body}");
            assert_eq!(body["error"], json!("invalid_ttl"));
        }

        let (status, body) = mint(
            &fixture,
            &session,
            mint_request(&holder, "workspace", Some(max)),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let claims = verified_assertion(&body).assertion;
        assert_eq!(
            claims.expires_at_ms - claims.issued_at_ms,
            summrise_core::grant::MAX_EPOCH_CREDENTIAL_AGE_MS,
            "the one-hour request is clamped to the epoch credential max"
        );
    }

    // --------------------------------------------------------------------------------------------
    // The six denial-matrix cases.
    // --------------------------------------------------------------------------------------------

    #[tokio::test]
    async fn a_valid_session_cannot_read_b_devices_captures_or_journal() {
        let mut fixture = Fixture::new("session-a");
        let b_id = fixture.seed_device(&workspace_b_hex(), &signing_key(DEVICE_B_KEY), "B desk");
        let (a_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
        let session = fixture.authenticate().await;

        // A name from B is refused at each device-shaped read exactly as an unknown id is: the
        // registry is keyed by (owner, id), so a foreign row is absent here, never a hint. No bytes.
        let (status, body) = send(
            fixture.app(),
            get_bearer(&format!("/fleet/{b_id}/tools"), &session),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "a foreign tool catalogue: {body}"
        );
        assert_eq!(body["error"], json!("unknown_device"));
        assert!(body["tools"].is_null(), "no B tools cross");

        let (status, body) = send(
            fixture.app(),
            get_bearer(&format!("/journal/read?device={b_id}"), &session),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "a foreign journal cursor: {body}"
        );
        assert_eq!(body["error"], json!("unknown_device"));
        assert!(body["rows"].is_null(), "no B journal rows cross");

        let (status, body) = send(
            fixture.app(),
            get_bearer(&format!("/activity/shot/{b_id}/deadbeef"), &session),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "a foreign capture: {body}");
        assert_eq!(body["error"], json!("unknown_device"));
        assert!(
            body.as_str().is_none() && body.get("data").is_none(),
            "no PNG bytes cross: {body}"
        );

        // A guessed id cannot even be renamed: the mutation guard denies it before touching the row.
        let (status, body) = send(
            fixture.app(),
            post_json_bearer(
                &format!("/fleet/{b_id}/name"),
                &session,
                json!({ "name": "hijacked" }),
            ),
        )
        .await;
        // A mutation guard is not a forwarding door: it answers a foreign row with the bare tenancy
        // code (the registry's own `owned_elsewhere`), never with content.
        assert_eq!(status, StatusCode::FORBIDDEN, "a foreign rename: {body}");
        assert_eq!(body["error"], json!("workspace_device_denied"));

        // The A-path twins succeed in the same test: one console, one principal, only A's rows.
        let (status, fleet) = send(fixture.app(), get_bearer("/fleet", &session)).await;
        assert_eq!(status, StatusCode::OK, "A's fleet reads: {fleet}");
        let rows = fleet.as_array().expect("an array");
        assert!(
            rows.iter().any(|row| row["id"] == json!(a_id)),
            "A is listed"
        );
        assert!(
            rows.iter().all(|row| row["id"] != json!(b_id)),
            "B is never listed"
        );
        let (status, body) = send(
            fixture.app(),
            get_bearer(&format!("/journal/read?device={a_id}"), &session),
        )
        .await;
        assert_ne!(
            status,
            StatusCode::FORBIDDEN,
            "A's own journal door is not denied: {status} {body}"
        );
        assert_ne!(body["error"], json!("workspace_audit_denied"));
        assert!(
            body["rows"].is_array() || body["error"] == json!("device reconnecting"),
            "A's journal door returns a window or the ordinary offline answer: {status} {body}"
        );
    }

    /// The fleet-wide presence read names no workspace and no device: the caller's verified workspace
    /// is the only scope, so putting another workspace's id (or device id) in the query changes
    /// nothing and never leaks a row.
    #[tokio::test]
    async fn the_presence_request_names_no_workspace_and_no_device() {
        let mut fixture = Fixture::new("presence-query");
        let b_id = fixture.seed_device(&workspace_b_hex(), &signing_key(DEVICE_B_KEY), "B desk");
        let (a_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
        let session = fixture.authenticate().await;

        let (status, plain) = send(fixture.app(), get_bearer("/fleet", &session)).await;
        assert_eq!(status, StatusCode::OK, "{plain}");
        let (status, named) = send(
            fixture.app(),
            get_bearer(
                &format!("/fleet?workspace={}&device={b_id}", workspace_b_hex()),
                &session,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{named}");
        assert_eq!(
            named, plain,
            "a client-named workspace or device changes nothing"
        );

        let rows = plain.as_array().expect("an array");
        assert!(
            rows.iter().any(|row| row["id"] == json!(a_id)),
            "A is listed"
        );
        assert!(
            rows.iter().all(|row| row["id"] != json!(b_id)),
            "B is never listed"
        );
        assert!(
            !plain.to_string().contains(&b_id),
            "B's id appears nowhere in the answer"
        );
    }

    #[tokio::test]
    async fn an_a_code_cannot_enroll_a_b_device_and_replay_fails() {
        let mut issuer = Fixture::new("code-a");
        let mut other = Fixture::new("code-b");
        let session = issuer.authenticate().await;
        let code = issuer.enroll(&session).await;
        other.copy_codes_from(&issuer);
        let b_key = signing_key(DEVICE_B_KEY);

        // The same code presented to B's enrollment door is refused and stays pending at its issuer.
        let (status, body) = other
            .register_with_code(&b_key, &code, other.now_ms())
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "a foreign code: {body}");
        assert_eq!(body["error"], json!("workspace_code_denied"));
        assert!(body["token"].is_null(), "no device token crossed");

        // One node id can never enroll a different Ed25519 key: the id is the public key, and the
        // refusal comes before the one-time code is touched.
        let (status, body) = issuer
            .register_with_mismatched_key(
                &signing_key(DEVICE_A_KEY),
                &b_key,
                &code,
                issuer.now_ms(),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "a different key: {body}");
        assert_eq!(body["error"], json!("id_mismatch"));
        assert!(body["token"].is_null(), "no device token crossed");

        // The owner can still spend it; a replay is refused by wire code alone.
        let (status, body) = issuer
            .register_with_code(&signing_key(DEVICE_A_KEY), &code, issuer.now_ms())
            .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the issuer's own code works: {body}"
        );
        let a_id = body["id"].as_str().expect("an id").to_owned();
        let a_token = body["token"].as_str().expect("a token").to_owned();

        // A name only A's workspace knows: it must never appear in a refusal B writes.
        let (status, body) = send(
            issuer.app(),
            post_json_bearer(
                &format!("/fleet/{a_id}/name"),
                &session,
                json!({ "name": "a-only-name" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "A names its own device: {body}");

        // B's registry now physically holds A's row (id, key, token hash, name) under A's owner hex.
        other.copy_devices_from(&issuer);
        let b_server = TestServer::start(&other.console).await;

        // A's enrollment token presented at B's channel is refused: the row is there, the owner is not.
        let error = try_open_channel(&b_server, &a_id, &a_token)
            .await
            .expect_err("A's token is refused at B");
        let (status, text) = http_refusal(&error);
        assert_eq!(status, 401, "a foreign credential: {text}");
        assert_eq!(
            serde_json::from_str::<Value>(&text).expect("a JSON refusal"),
            json!({ "error": "unauthorized" }),
            "the refusal is the bare wire code: {text}"
        );
        let issuer_hex = issuer.workspace_hex();
        let other_hex = other.workspace_hex();
        for secret in [
            a_id.as_str(),
            a_token.as_str(),
            "a-only-name",
            issuer_hex.as_str(),
            other_hex.as_str(),
        ] {
            assert!(
                !text.contains(secret),
                "the refusal names nothing it did not own ({secret}): {text}"
            );
        }
        assert!(text.len() <= 64, "the refusal text is bounded: {text}");

        // The refusal is a denial line: the door's code, never a workspace.
        let b_session = other.authenticate().await;
        let (status, denials) =
            send(other.app(), get_bearer("/denials?limit=50", &b_session)).await;
        assert_eq!(status, StatusCode::OK, "the denial log reads: {denials}");
        let denial = denials
            .as_array()
            .expect("an array")
            .iter()
            .find(|row| {
                row["detail"] == json!("bad_device_token") && row["device_id"] == json!(a_id)
            })
            .expect("the refused channel is one denial line");
        assert_eq!(denial["kind"], json!("denied"));
        assert_eq!(denial["status"], json!(401));

        // The A-path twin: the same bytes at A's channel are admitted.
        let a_server = TestServer::start(&issuer.console).await;
        let _admitted = open_channel(&a_server, &a_id, &a_token).await;

        let (status, body) = issuer
            .register_with_code(&b_key, &code, issuer.now_ms())
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "a replay is refused: {body}");
        assert_eq!(body["error"], json!("unknown_code"));
        assert!(body["token"].is_null(), "a replay mints nothing");

        // A restart keeps the row's owner A: B's copy of the row is never rewritten into B.
        issuer.reload();
        other.reload();
        let issuer_hex = issuer.workspace_hex();
        assert_eq!(
            stored_owner(&issuer, &a_id),
            Some(issuer_hex.clone()),
            "A's own registry keeps A as owner"
        );
        assert_eq!(
            stored_owner(&other, &a_id),
            Some(issuer_hex),
            "B's registry still records A as the owner of the copied row"
        );
    }

    /// The channel's one credential check is (workspace, id): a device token minted in B is refused
    /// at A's channel route exactly like an unknown one, and neither the answer nor the denial row
    /// names a workspace.
    #[tokio::test]
    async fn a_device_token_from_another_workspace_is_refused_at_the_channel() {
        let a = Fixture::new("channel-a");
        let b = Fixture::new("channel-b");
        let (_a_id, a_token) = a.register(&signing_key(DEVICE_A_KEY)).await;
        let (b_id, b_token) = b.register(&signing_key(DEVICE_B_KEY)).await;

        let a_server = TestServer::start(&a.console).await;
        let error = try_open_channel(&a_server, &b_id, &b_token)
            .await
            .expect_err("B's device token is refused at A's channel");
        let (status, text) = http_refusal(&error);
        assert_eq!(status, 401, "a foreign credential: {text}");
        assert_eq!(
            serde_json::from_str::<Value>(&text).expect("a JSON refusal"),
            json!({ "error": "unauthorized" }),
            "the refusal is the bare wire code: {text}"
        );
        let a_hex = a.workspace_hex();
        let b_hex = b.workspace_hex();
        for secret in [
            a_hex.as_str(),
            b_hex.as_str(),
            a_token.as_str(),
            b_token.as_str(),
        ] {
            assert!(
                !text.contains(secret),
                "the refusal names nothing it did not own ({secret}): {text}"
            );
        }
        assert!(text.len() <= 64, "the refusal text is bounded: {text}");

        // The denial row keeps the door's code and the presented id, never a workspace.
        let session = a.authenticate().await;
        let (status, denials) = send(a.app(), get_bearer("/denials?limit=50", &session)).await;
        assert_eq!(status, StatusCode::OK, "the denial log reads: {denials}");
        let denial = denials
            .as_array()
            .expect("an array")
            .iter()
            .find(|row| {
                row["detail"] == json!("bad_device_token") && row["device_id"] == json!(b_id)
            })
            .expect("the refused channel is one denial line");
        assert_eq!(denial["kind"], json!("denied"));
        assert_eq!(denial["status"], json!(401));
        let row = denial.to_string();
        for workspace in [a_hex.as_str(), b_hex.as_str()] {
            assert!(
                !row.contains(workspace),
                "the denial row names no workspace ({workspace}): {row}"
            );
        }

        // The A-path twin at B: the same token opens the channel of the workspace that minted it.
        let b_server = TestServer::start(&b.console).await;
        let _admitted = open_channel(&b_server, &b_id, &b_token).await;
    }

    #[tokio::test]
    async fn an_a_token_cannot_call_b_mcp() {
        let a = Fixture::new("token-a");
        let b = Fixture::new("token-b");
        let (a_id, _) = a.register(&signing_key(DEVICE_A_KEY)).await;
        let session = a.authenticate().await;
        let token = a
            .create_aggregate_token(&session, std::slice::from_ref(&a_id))
            .await;

        let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
        // A's bearer on A's aggregate door still works.
        let (status, body) =
            send(a.app(), post_json_bearer("/mcp/all", &token, ping.clone())).await;
        assert_eq!(status, StatusCode::OK, "A's token works at A: {body}");
        assert_eq!(body["result"], json!({}), "A's twin is a real answer");

        // The same bytes on B's door fail authentication: B never finds A's hash in its workspace.
        let (status, body) = send(b.app(), post_json_bearer("/mcp/all", &token, ping)).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "A's token is refused by B: {body}"
        );
        assert_eq!(body["error"], json!("unauthorized"));
        let serialized = body.to_string();
        assert!(!serialized.contains(&token), "the token never crosses");
        assert!(!serialized.contains(&a_id), "A's device never crosses");
    }

    /// The workspace profile is enforced on the standard door too, not only on `/mcp/all`: `open`
    /// admits a device token at its own device, `strict` refuses it until the workspace records a
    /// grant for that device.
    #[tokio::test]
    async fn the_workspace_profile_is_enforced_on_the_standard_mcp_door() {
        let fixture = Fixture::new("mcp-id-policy");
        let (device_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
        let session = fixture.authenticate().await;
        let token = fixture.create_device_token(&session, &device_id).await;
        let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
        let door = format!("/mcp/{device_id}");

        // Open is the single-owner default: the device token reaches its own device.
        let (status, body) =
            send(fixture.app(), post_json_bearer(&door, &token, ping.clone())).await;
        assert_eq!(status, StatusCode::OK, "open admits: {body}");
        assert_eq!(body["result"], json!({}), "open's answer is the device's");

        // Strict is the multi-principal profile: with no workspace grant the same call is refused.
        let (status, body) = send(
            fixture.app(),
            post_json_bearer("/workspace/policy", &session, json!({ "policy": "strict" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "the admin sets strict: {body}");
        let (status, body) =
            send(fixture.app(), post_json_bearer(&door, &token, ping.clone())).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "strict refuses: {body}");
        assert_eq!(body["error"], json!("workspace_policy_denied"));
        assert!(
            body["result"].is_null(),
            "nothing reached the device: {body}"
        );
        assert!(
            audit_lines(&fixture)
                .await
                .iter()
                .any(|row| row["kind"] == json!("denied")
                    && row["detail"] == json!("workspace_policy_denied")),
            "the refusal is audited"
        );

        // The explicit grant is what strict admits: the same call succeeds once it is recorded.
        let (status, body) = send(
            fixture.app(),
            post_json_bearer(
                "/workspace/grants",
                &session,
                json!({ "device_id": device_id }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "the admin grants: {body}");
        let (status, body) = send(fixture.app(), post_json_bearer(&door, &token, ping)).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "strict admits a granted device: {body}"
        );
        assert_eq!(body["result"], json!({}));
    }

    /// The one composition rule at the door: the credential (and its own tool allow-list) decides
    /// first, the workspace profile is applied after it, and no profile or grant ever widens the
    /// allow-list. Each refusal stays the bare wire code plus the caller's own input.
    #[tokio::test]
    async fn the_workspace_policy_is_checked_after_the_credential_and_never_widens_it() {
        let fixture = Fixture::new("policy-order");
        let (device_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
        let session = fixture.authenticate().await;
        // This token permits exactly one tool: files.read.
        let token = fixture.create_device_token(&session, &device_id).await;
        let door = format!("/mcp/{device_id}");
        let call = |tool: &str| {
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": tool, "arguments": {} },
            })
        };

        // `open` has no workspace grant to give: the allow-list alone refuses a tool outside it.
        let (status, body) = send(
            fixture.app(),
            post_json_bearer(&door, &token, call("terminal.read")),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "open narrows: {body}");
        assert_eq!(body["error"]["code"], json!(-32001));
        assert_eq!(body["error"]["data"]["tool"], json!("terminal.read"));
        assert!(
            !body.to_string().contains(&device_id),
            "the allow-list refusal names the tool, not the machine: {body}"
        );

        // `strict` without a grant refuses the device even for the tool the token permits: the
        // profile is applied after the credential admitted it, and it is the stricter rule.
        let (status, body) = send(
            fixture.app(),
            post_json_bearer("/workspace/policy", &session, json!({ "policy": "strict" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "the admin sets strict: {body}");
        let (status, body) = send(
            fixture.app(),
            post_json_bearer(&door, &token, call("files.read")),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "strict refuses: {body}");
        assert_eq!(body["error"], json!("workspace_policy_denied"));

        // The grant admits the device, and the token's allow-list still narrows it: a grant is a
        // second rule, never a replacement for the credential's own list.
        let (status, body) = send(
            fixture.app(),
            post_json_bearer(
                "/workspace/grants",
                &session,
                json!({ "device_id": device_id }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "the admin grants: {body}");
        let (status, body) = send(
            fixture.app(),
            post_json_bearer(&door, &token, call("terminal.read")),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "the grant does not widen the token: {body}"
        );
        assert_eq!(
            body["error"]["code"],
            json!(-32001),
            "the allow-list is still the rule that refused: {body}"
        );
    }

    /// One peer-door call: a node token or a session, and the service it asks for.
    async fn peer_resolve(fixture: &Fixture, bearer: &str, service: &str) -> (StatusCode, Value) {
        send(
            fixture.app(),
            post_json_bearer("/peer/resolve", bearer, json!({ "service": service })),
        )
        .await
    }

    /// Retry the peer door until the serving node's registration reaches the directory: the first
    /// answer that is not the policy refusal is the settled one.
    async fn wait_for_peer(fixture: &Fixture, bearer: &str, service: &str) -> (StatusCode, Value) {
        for _ in 0..100 {
            let answer = peer_resolve(fixture, bearer, service).await;
            if answer.0 != StatusCode::FORBIDDEN {
                return answer;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the service registration never reached the directory");
    }

    /// **A NODE CALLS A NODE, AND A SHARE IS THE ONLY WAY ACROSS.**
    ///
    /// The peer door is one tenancy decision: a service another node registered in the same
    /// workspace is callable by default under `open`, `strict` narrows that to the admin's service
    /// ACL, and the caller's own tool list narrows either. A share is the explicit cross-workspace
    /// object, audited and revocable; its admission rule is proven in `workspace`'s unit tests because
    /// a foreign principal cannot be a session of this console (the session store refuses a row owned
    /// by another workspace), so this HTTP test covers the same-workspace decision and the share's
    /// lifecycle.
    #[tokio::test]
    async fn same_workspace_devices_are_callable_by_default_and_shares_are_explicit() {
        let fixture = Fixture::new("d2d");
        let (caller_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
        let (service_id, service_token) = fixture.register(&signing_key(DEVICE_B_KEY)).await;
        let session = fixture.authenticate().await;
        // The caller is a node: a permanent token naming exactly this machine, and both services.
        let caller = fixture
            .create_node_token(&session, &caller_id, &["files.read", "terminal.read"])
            .await;

        // The serving node comes online and registers what it offers.
        let server = TestServer::start(&fixture.console).await;
        let mut node = open_channel(&server, &service_id, &service_token).await;
        node.send(WsMessage::Text(
            json!({ "services": { "v": 1, "names": ["files.read", "terminal.read"] } }).to_string(),
        ))
        .await
        .expect("the node registers its services");

        // Open is the single-owner default: the peer's services are callable with no grant at all.
        let (status, body) = wait_for_peer(&fixture, &caller, "files.read").await;
        assert_eq!(status, StatusCode::OK, "open admits the peer: {body}");
        assert_eq!(body["resolution"], json!("resolved"));
        assert_eq!(
            body["device"],
            json!(service_id),
            "the serving node answers"
        );
        assert!(body.get("name").is_none(), "no node label is disclosed");
        let (status, body) = peer_resolve(&fixture, &caller, "terminal.read").await;
        assert_eq!(status, StatusCode::OK, "open admits both services: {body}");

        // Strict narrows the default: the same call is refused until the ACL records the service.
        let (status, body) = send(
            fixture.app(),
            post_json_bearer("/workspace/policy", &session, json!({ "policy": "strict" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "the admin sets strict: {body}");
        let (status, body) = peer_resolve(&fixture, &caller, "files.read").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "strict refuses: {body}");
        assert_eq!(body["error"], json!("workspace_policy_denied"));
        let text = body.to_string();
        for secret in [service_id.as_str(), caller_id.as_str()] {
            assert!(
                !text.contains(secret),
                "the refusal names no node ({secret}): {text}"
            );
        }

        // The admin's service ACL admits exactly the service it names.
        let (status, body) = send(
            fixture.app(),
            post_json_bearer(
                "/workspace/services",
                &session,
                json!({ "device_id": service_id, "service": "files.read" }),
            ),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the admin grants the service: {body}"
        );
        let (status, body) = peer_resolve(&fixture, &caller, "files.read").await;
        assert_eq!(status, StatusCode::OK, "the ACL admits: {body}");
        assert_eq!(body["device"], json!(service_id));
        let (status, body) = peer_resolve(&fixture, &caller, "terminal.read").await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "the ACL admits one service only: {body}"
        );

        // A share is the explicit cross-workspace object: one service, one peer, audited, revocable.
        let peer = workspace_b_hex();
        let (status, body) = send(
            fixture.app(),
            post_json_bearer(
                "/workspace/shares",
                &session,
                json!({ "peer": peer, "device_id": service_id, "service": "files.read" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "the admin shares: {body}");
        let share_id = body["shares"][0]["id"]
            .as_str()
            .expect("the share id")
            .to_owned();
        assert_eq!(body["shares"][0]["service"], json!("files.read"));
        assert!(
            body["shares"][0].get("peer").is_none(),
            "the peer workspace is not on the wire: {body}"
        );
        let rows = audit_lines(&fixture).await;
        assert!(
            rows.iter()
                .any(|row| row["kind"] == json!("workspace.share")),
            "the share is audited: {rows:?}"
        );

        let (status, body) = send(
            fixture.app(),
            post_json_bearer(
                "/workspace/shares/revoke",
                &session,
                json!({ "id": share_id }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "the admin revokes: {body}");
        assert!(
            body["shares"].as_array().expect("a list").is_empty(),
            "the share is gone: {body}"
        );
        let rows = audit_lines(&fixture).await;
        assert!(
            rows.iter()
                .any(|row| row["kind"] == json!("workspace.share_revoke")),
            "the revocation is audited: {rows:?}"
        );
    }

    #[tokio::test]
    async fn aggregate_proxy_never_names_a_b_device() {
        let mut fixture = Fixture::new("aggregate-a");
        let (a_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
        let local_hex = fixture.workspace_hex();
        // First present B's id as owned so the token can name it, then move the row to B and reload.
        let b_id = fixture.seed_device(&local_hex, &signing_key(DEVICE_B_KEY), "B desk");
        let session = fixture.authenticate().await;
        let token = fixture
            .create_aggregate_token(&session, &[a_id.clone(), b_id.clone()])
            .await;
        fixture.seed_device(&workspace_b_hex(), &signing_key(DEVICE_B_KEY), "B desk");
        assert_eq!(b_id, public_hex(&signing_key(DEVICE_B_KEY)));

        let (status, body) = send(
            fixture.app(),
            post_json_bearer(
                "/mcp/all",
                &token,
                json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
            ),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "A's aggregate initialize works: {body}"
        );
        let text = body.to_string();
        assert!(text.contains(&a_id), "A's device is named: {text}");
        assert!(!text.contains(&b_id), "B's device is never named: {text}");
        assert!(!text.contains("B desk"), "B's name is never named: {text}");
    }

    // --------------------------------------------------------------------------------------------
    // R48 device-resolution authz: resolution never runs before a credential, and it never tells a
    // guessed id that exists elsewhere from one that exists nowhere.
    // --------------------------------------------------------------------------------------------

    /// Every device-naming door, built for a device id the caller guessed.
    ///
    /// One entry per door so a matrix can compare the same door across ids: the checks inside are the
    /// production ones (extractors included), not a second copy of the authorization rules.
    fn unauthenticated_doors(id: &str) -> Vec<(&'static str, Request<Body>)> {
        let json_post = |uri: String, body: Value| {
            Request::builder()
                .method("POST")
                .uri(uri)
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json")
                .body(Body::from(body.to_string()))
                .expect("a request")
        };
        let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });
        vec![
            (
                "standard mcp",
                json_post(format!("/mcp/{id}"), ping.clone()),
            ),
            (
                "aggregate mcp",
                json_post("/mcp/all".to_owned(), ping.clone()),
            ),
            (
                "custom mcp",
                json_post(
                    "/mcp".to_owned(),
                    json!({ "device_id": id, "request": ping }),
                ),
            ),
            (
                "fleet tools",
                Request::builder()
                    .uri(format!("/fleet/{id}/tools"))
                    .body(Body::empty())
                    .expect("a request"),
            ),
            (
                "fleet connections",
                Request::builder()
                    .uri(format!("/fleet/{id}/connections"))
                    .body(Body::empty())
                    .expect("a request"),
            ),
            (
                "fleet rename",
                json_post(format!("/fleet/{id}/name"), json!({ "name": "x" })),
            ),
            (
                "journal read",
                Request::builder()
                    .uri(format!("/journal/read?device={id}"))
                    .body(Body::empty())
                    .expect("a request"),
            ),
            (
                "workspace grant",
                json_post("/workspace/grants".to_owned(), json!({ "device_id": id })),
            ),
            (
                "grant create",
                json_post("/grants".to_owned(), json!({ "device_id": id })),
            ),
            (
                "capture",
                Request::builder()
                    .uri(format!("/activity/shot/{id}/deadbeef"))
                    .body(Body::empty())
                    .expect("a request"),
            ),
            (
                "terminal stream",
                Request::builder()
                    .uri(format!("/terminal/{id}/session/stream"))
                    .body(Body::empty())
                    .expect("a request"),
            ),
            (
                "device channel",
                Request::builder()
                    .uri(format!("/devices/{id}/channel"))
                    .header(header::CONNECTION, "Upgrade")
                    .header(header::UPGRADE, "websocket")
                    .header(header::SEC_WEBSOCKET_VERSION, "13")
                    .header(header::SEC_WEBSOCKET_KEY, "dGhlIHNhbXBsZSBub25jZQ==")
                    .body(Body::empty())
                    .expect("a request"),
            ),
        ]
    }

    /// The answer with every guessed id (and its short door form) replaced, so two answers can be
    /// compared for everything except the caller's own input.
    fn mask_ids(text: &str, ids: &[&str]) -> String {
        let mut masked = text.to_owned();
        for id in ids {
            let short = format!("{}…", &id[..12]);
            masked = masked.replace(&short, "<id>").replace(id, "<id>");
        }
        masked
    }

    /// **AN UNAUTHENTICATED CALLER CANNOT TELL DEVICES APART.** Every door that names a device
    /// authenticates before it resolves. With no credential, a registered id, a foreign workspace's
    /// id and an id that exists nowhere get the same answer and the same bounded body (the only
    /// variable text is the id the caller itself sent), and no audit line: a forward needs a
    /// credential, so its absence is what the refusal proves. The websocket door answers its
    /// extractor's 426 before the handler on a router with no upgradeable connection; that answer is
    /// the same for every id too, which is the property under test.
    #[tokio::test]
    async fn an_unauthenticated_caller_cannot_tell_devices_apart() {
        let mut fixture = Fixture::new("unauth-device-matrix");
        // Seed first: `seed_device` reloads the console.
        let foreign = fixture.seed_device(&workspace_b_hex(), &signing_key(DEVICE_B_KEY), "B desk");
        let (local, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
        let missing = "cd".repeat(32);
        let ids = [local.as_str(), foreign.as_str(), missing.as_str()];
        let workspace = fixture.workspace_hex();
        let audit_before = audit_lines(&fixture).await;

        let mut not_unauthorized = Vec::new();
        let door_count = unauthenticated_doors(ids[0]).len();
        for index in 0..door_count {
            let mut answers = Vec::new();
            for id in ids {
                let (door, request) = unauthenticated_doors(id).swap_remove(index);
                let (status, body) = send(fixture.app(), request).await;
                answers.push((door, status, body));
            }
            let door = answers[0].0;
            let first_status = answers[0].1;
            for (_, status, body) in &answers {
                assert_eq!(
                    *status, first_status,
                    "{door}: the status depends on which id was guessed: {body}"
                );
                let text = body.to_string();
                assert!(text.len() <= 1024, "{door}: the refusal is bounded: {text}");
                assert_eq!(
                    mask_ids(&text, &ids),
                    mask_ids(&answers[0].2.to_string(), &ids),
                    "{door}: the answer depends on which id was guessed: {text}"
                );
                assert!(!text.contains("B desk"), "{door}: no device name: {text}");
                assert!(
                    !text.contains(&workspace),
                    "{door}: no workspace id: {text}"
                );
            }
            if first_status != StatusCode::UNAUTHORIZED {
                not_unauthorized.push((door, first_status));
            }
        }
        // The upgrade extractor is the only door that answers before its handler; it must not be a
        // second door hiding a registry answer.
        assert_eq!(
            not_unauthorized,
            vec![("device channel", StatusCode::UPGRADE_REQUIRED)],
            "only the websocket extractor answers before the handler"
        );
        // Reading the audit needs a session, and issuing one writes its own `auth` line. Drop those
        // from both reads: what is compared is everything the matrix itself could have written.
        fn without_auth(mut lines: Vec<Value>) -> Vec<Value> {
            lines.retain(|line| line["kind"] != json!("auth"));
            lines
        }
        assert_eq!(
            without_auth(audit_lines(&fixture).await),
            without_auth(audit_before),
            "an unauthenticated call forwards nothing, so it audits nothing"
        );
    }

    /// **A TOKEN THAT DOES NOT NAME A MACHINE LEARNS NOTHING FROM THE REGISTRY.** A live device token
    /// for A (and a fleet token) at B's standard MCP door gets one answer whether B is registered
    /// here, owned by another workspace, or nowhere: the same 401 naming only the token's own door.
    /// The registry is asked only about a device the credential names, so a refused probe is not a use.
    #[tokio::test]
    async fn a_token_that_does_not_name_a_machine_learns_nothing_from_the_registry() {
        let mut fixture = Fixture::new("token-probe");
        let (a_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
        let (b_local, _) = fixture.register(&signing_key(DEVICE_B_KEY)).await;
        let b_foreign = fixture.seed_device(&workspace_b_hex(), &signing_key(0x9f), "B desk");
        let missing = "cd".repeat(32);
        let session = fixture.authenticate().await;
        let device_token = fixture.create_device_token(&session, &a_id).await;
        let fleet_token = fixture
            .create_aggregate_token(&session, std::slice::from_ref(&a_id))
            .await;
        let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });

        for (token, token_door) in [
            (&device_token, format!("/mcp/{}…", &a_id[..12])),
            (&fleet_token, "/mcp/all".to_owned()),
        ] {
            let ids = [b_local.as_str(), b_foreign.as_str(), missing.as_str()];
            let mut answers = Vec::new();
            for id in ids {
                answers.push(
                    send(
                        fixture.app(),
                        post_json_bearer(&format!("/mcp/{id}"), token, ping.clone()),
                    )
                    .await,
                );
            }
            // The requested id is the caller's own input; every answer is compared with it masked.
            let masked: Vec<(StatusCode, String)> = answers
                .iter()
                .map(|(status, body)| (*status, mask_ids(&body.to_string(), &ids)))
                .collect();
            assert_eq!(
                masked[0], masked[1],
                "a registered machine and a foreign one answer the same"
            );
            assert_eq!(
                masked[1], masked[2],
                "a foreign machine and no machine answer the same"
            );
            assert_eq!(masked[0].0, StatusCode::UNAUTHORIZED);
            let text = &masked[0].1;
            assert!(
                text.contains(&token_door),
                "the refusal names the token's own door {token_door}: {text}"
            );
            assert!(!text.contains("B desk"), "{text}");
        }

        let (_, list) = send(fixture.app(), get_bearer("/tokens", &session)).await;
        assert!(
            list.as_array()
                .expect("a token list")
                .iter()
                .all(|row| row.get("last_used_ms").is_none()),
            "a refused probe marks no token used: {list}"
        );
    }

    #[tokio::test]
    async fn access_email_never_selects_a_workspace() {
        let mut fixture = Fixture::with_access("access-a", true);
        let b_id = fixture.seed_device(&workspace_b_hex(), &signing_key(DEVICE_B_KEY), "B desk");
        let (a_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;

        // A verified Access assertion whose email claims B's identity names a person, never a workspace.
        let jwt = access_assertion("operator@workspace-b.example");
        let request = Request::builder()
            .uri("/fleet")
            .method("GET")
            .header(ACCESS_HEADER, jwt)
            .body(Body::empty())
            .expect("a request");
        let (status, fleet) = send(fixture.app(), request).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the verified email signs in: {fleet}"
        );
        let text = fleet.to_string();
        assert!(
            text.contains(&a_id),
            "the local workspace's device is listed"
        );
        assert!(
            !text.contains(&b_id),
            "the email never selects B's workspace"
        );
        assert!(!text.contains("B desk"), "no B content follows the email");
    }

    fn access_assertion(email: &str) -> String {
        use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
        use std::time::{SystemTime, UNIX_EPOCH};
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some("test-key".to_owned());
        let exp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("a clock after the epoch")
            .as_secs()
            + 3600;
        let claims = json!({
            "aud": ACCESS_AUDIENCE,
            "iss": ACCESS_ISSUER,
            "exp": exp,
            "email": email,
        });
        encode(
            &header,
            &claims,
            &EncodingKey::from_rsa_pem(ACCESS_KEY_PEM.as_bytes()).expect("the signing key"),
        )
        .expect("the assertion is signed")
    }

    /// The sixth case is the untouched `tests/console.rs` suite, run verbatim by the GREEN command in
    /// the report. This smoke test keeps a local executable witness in this target too.
    #[tokio::test]
    async fn every_existing_console_http_test_still_passes() {
        let fixture = Fixture::new("smoke");
        let (a_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
        let session = fixture.authenticate().await;
        let (status, health) = send(fixture.app(), get_bearer("/health", &session)).await;
        assert_eq!(status, StatusCode::OK, "health is unchanged: {health}");
        let (status, fleet) = send(fixture.app(), get_bearer("/fleet", &session)).await;
        assert_eq!(status, StatusCode::OK, "the fleet is unchanged: {fleet}");
        assert!(
            fleet.to_string().contains(&a_id),
            "the A path still succeeds"
        );
    }

    /// C4-6: `/health` is unauthenticated, so it may state aggregate numbers and nothing that names
    /// anything. The workspace, a device (id and operator-given name), the service its live channel
    /// serves and the operator's session are all in the state the answer is built from; none of them
    /// may appear in it, and every member it does carry is one of the aggregate fields below.
    #[tokio::test]
    async fn health_carries_no_workspace_device_service_or_principal_name() {
        let mut fixture = Fixture::new("health-redaction");
        let workspace = fixture.workspace_hex();
        let named = "DESKTOP-OPERATOR-NAMED";
        let named_id = fixture.seed_device(&workspace, &signing_key(DEVICE_A_KEY), named);
        let (connected_id, token) = fixture.register(&signing_key(DEVICE_B_KEY)).await;
        let server = TestServer::start(&fixture.console).await;
        let session = fixture.authenticate().await;
        let mut socket = open_channel(&server, &connected_id, &token).await;
        register_services(&mut socket, &["healthprobe"]).await;
        wait_for_services(&fixture, &session, &connected_id, Some(&["healthprobe"])).await;

        let (status, body) = send(fixture.app(), get("/health")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let text = body.to_string();
        for secret in [
            workspace.as_str(),
            named_id.as_str(),
            connected_id.as_str(),
            named,
            "healthprobe",
            session.as_str(),
        ] {
            assert!(
                !text.contains(secret),
                "the unauthenticated answer names {secret}: {text}"
            );
        }
        let mut members: Vec<&str> = body
            .as_object()
            .expect("a JSON object")
            .keys()
            .map(String::as_str)
            .collect();
        members.sort_unstable();
        assert_eq!(
            members,
            [
                "access_configured",
                "control_pending",
                "control_stuck",
                "devices",
                "features",
                "max_epoch_credential_age_ms",
                "max_queued_frames",
                "online",
                "presence_window_ms",
                "status",
                "uptime_s",
                "version",
            ],
            "every member is an aggregate field: {body}"
        );
    }

    /// C4-6: the two bounds an operator reads from `/health` are the code's own numbers, and the
    /// counts are aggregates: `online` is a subset of `devices`, never a list, and an idle console
    /// owes no epoch fact and has none stuck.
    #[tokio::test]
    async fn health_counts_are_aggregate_and_presence_window_is_bounded() {
        let fixture = Fixture::new("health-bounds");
        let (status, body) = send(fixture.app(), get("/health")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            body["presence_window_ms"],
            json!(150_000),
            "a frame inside 150 s is presence: {body}"
        );
        assert_eq!(
            body["max_epoch_credential_age_ms"],
            json!(600_000),
            "an epoch-bearing credential may not outlive 10 min: {body}"
        );
        assert_eq!(
            body["control_pending"],
            json!(0),
            "an idle console owes no epoch fact: {body}"
        );
        assert_eq!(
            body["control_stuck"],
            json!(0),
            "nothing has waited past the 60 s gate: {body}"
        );
        assert_eq!(body["features"]["presence_view"], json!(1), "{body}");
        assert_eq!(body["features"]["control_ack"], json!(1), "{body}");
        let devices = body["devices"].as_u64().expect("a count");
        let online = body["online"].as_u64().expect("a count");
        assert!(
            online <= devices,
            "online is a subset of the known devices: {body}"
        );
    }

    /// C4-6: the new `/health` members are additive. A page written against the old answer still reads
    /// every field it knew, under the same name and type; serde ignores the members it does not name.
    #[tokio::test]
    async fn the_health_members_are_additive_so_an_old_page_ignores_them() {
        #[derive(serde::Deserialize)]
        struct OldFeatures {
            service_uri: u32,
        }
        #[derive(serde::Deserialize)]
        #[allow(dead_code)] // The old page's whole struct: parsing it is the proof, not using each field.
        struct OldHealth {
            status: String,
            devices: usize,
            online: usize,
            uptime_s: u64,
            access_configured: bool,
            max_queued_frames: usize,
            version: String,
            features: OldFeatures,
        }

        let fixture = Fixture::new("health-additive");
        let (status, body) = send(fixture.app(), get("/health")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let old: OldHealth =
            serde_json::from_value(body.clone()).expect("an old page reads the answer it knew");
        assert_eq!(old.status, "ok");
        assert_eq!(old.features.service_uri, 1);
        assert!(
            body.get("presence_window_ms").is_some()
                && body.get("max_epoch_credential_age_ms").is_some(),
            "the new members are present, not replacements: {body}"
        );
    }

    /// The T6 hand-off proven over a real device channel: a fake device connects on the loopback
    /// WebSocket, the console records its owner at connect, and only then are the stream and journal
    /// cursors served. The foreign-id twins are refused before a frame or a row is produced.
    #[tokio::test]
    async fn a_fake_device_admits_before_stream_and_journal_guards() {
        let mut fixture = Fixture::new("fake-ws-admission");
        // Seed first: `seed_device` reloads the console, and the test server must capture that instance.
        let b_id = fixture.seed_device(&workspace_b_hex(), &signing_key(DEVICE_B_KEY), "B desk");
        let (a_id, token) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
        let server = TestServer::start(&fixture.console).await;
        let mut device = open_channel(&server, &a_id, &token).await;
        tokio::task::yield_now().await;

        // The console's connect path subscribes to the device's journal before any operator cursor.
        let welcome = tokio::time::timeout(Duration::from_secs(3), device.next())
            .await
            .expect("a device channel is opened")
            .expect("the socket stays open")
            .expect("a frame");
        assert!(
            format!("{welcome:?}").contains("events"),
            "the connect path admits the device before serving a cursor: {welcome:?}"
        );
        device
            .send(WsMessage::Text(
                json!({ "host": { "machine": "workshop", "caps": [] } }).to_string(),
            ))
            .await
            .expect("the first host frame is sent");
        tokio::time::sleep(Duration::from_millis(100)).await;

        // A real fake device answers the console's transaction probe, the stream's parked read and a
        // journal cursor. Nothing reaches a shell: every byte below is a scripted MCP answer.
        let device_task = tokio::spawn(async move {
            loop {
                let Ok(frame) =
                    tokio::time::timeout(Duration::from_secs(12), next_frame(&mut device)).await
                else {
                    break;
                };
                let tool = frame["mcp"]["params"]["name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                let body = match tool.as_str() {
                    "txn.begin" => json!({
                        "content": [{"type": "text", "text": r#"{"txn":"t8-admit"}"#}],
                        "isError": false,
                        "structuredContent": {"txn": "t8-admit"},
                    }),
                    "terminal.read" => json!({
                        "content": [{"type": "text", "text":
                            r#"{"data":"admitted-a","cursor":19,"alive":true}"#}],
                        "isError": false,
                    }),
                    "journal.get" => json!({
                        "content": [{"type": "text", "text":
                            r#"{"journal":true,"oldest_seq":1,"last_seq":1,"rows":[
                                {"seq":1,"ts":"2026-01-01T00:00:00Z","type":"call",
                                 "tool":"files.read","ok":true}],"more":false}"#}],
                        "isError": false,
                    }),
                    _ => continue,
                };
                answer_frame(
                    &mut device,
                    &frame,
                    json!({ "jsonrpc": "2.0", "result": body }),
                )
                .await;
            }
        });

        let session = fixture.authenticate().await;
        let sse = raw_get(
            &server,
            &format!("/terminal/{a_id}/session-1/stream?from=7"),
            &format!("Authorization: Bearer {session}\r\n"),
            "admitted-a",
        )
        .await;
        assert!(sse.starts_with("HTTP/1.1 200"), "A's stream twin: {sse}");
        assert!(
            sse.contains("event: output"),
            "A's stream pushes output: {sse}"
        );
        assert!(
            sse.contains("admitted-a"),
            "A's admitted frame arrives: {sse}"
        );

        device_task.abort();

        // B's guessed ids reach the same two guards and get the unknown id's answer: no frame, no row.
        let (status, body) = send(
            fixture.app(),
            get_bearer(&format!("/terminal/{b_id}/session-1/stream"), &session),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "a foreign stream: {body}");
        assert_eq!(body["error"], json!("unknown_device"));
        assert!(body.get("data").is_none() && body.as_str().is_none());

        let (status, body) = send(
            fixture.app(),
            get_bearer(&format!("/journal/read?device={b_id}"), &session),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "a foreign cursor: {body}");
        assert_eq!(body["error"], json!("unknown_device"));
        assert!(body["rows"].is_null(), "no B journal rows cross");
    }

    fn delete_bearer(uri: &str, session: &str) -> Request<Body> {
        Request::builder()
            .uri(uri)
            .method("DELETE")
            .header(header::AUTHORIZATION, format!("Bearer {session}"))
            .body(Body::empty())
            .expect("a request")
    }

    // --------------------------------------------------------------------------------------------
    // The workspace policy routes: one read for a member, two admin writes.
    // --------------------------------------------------------------------------------------------

    /// A device removal is a revocation event: the workspace's grant epoch moves, so every grant and
    /// token minted before it is stale even inside its own expiry. A token row from before the epoch
    /// field is still a credential (the rolling-upgrade read), and the bump survives a reload.
    #[tokio::test]
    async fn removing_a_device_bumps_epoch_and_refuses_stale_grants() {
        let mut fixture = Fixture::new("epoch-bump");
        let (device_id, token) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
        let (other_id, _) = fixture.register(&signing_key(DEVICE_B_KEY)).await;
        let session = fixture.authenticate().await;
        // A device that advertised the pin keeps the epoch-bearing grant shape this test asserts.
        // The status frame and the capability are recorded together, so waiting for online is the
        // barrier before any grant is minted.
        let server = TestServer::start(&fixture.console).await;
        let mut pinned = open_channel(&server, &device_id, &token).await;
        pinned
            .send(WsMessage::Text(
                json!({
                    "host": { "machine": "workshop", "caps": [] },
                    "features": { "control_state": 1 }
                })
                .to_string(),
            ))
            .await
            .expect("the status frame is sent");
        let mut online = false;
        for _ in 0..100 {
            let (_, health) = send(fixture.app(), get_bearer("/health", &session)).await;
            if health["online"] == json!(1) {
                online = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(online, "the pinned device's status frame was recorded");
        let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
        let door = format!("/mcp/{device_id}");
        let grant_body = || {
            json!({
                "device_id": device_id,
                "tools": ["files.read"],
                "expires_in_s": 60,
            })
        };

        // One grant and one token, both minted at the opening epoch.
        let (status, grant) = send(
            fixture.app(),
            post_json_bearer("/grants", &session, grant_body()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "the console signs: {grant}");
        let stale_grant = hex(&serde_json::to_vec(&grant).expect("grant JSON"));
        let (token_id, token) = fixture
            .create_device_token_with_id(&session, &device_id)
            .await;
        let (status, body) =
            send(fixture.app(), post_json_bearer(&door, &token, ping.clone())).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the token is live at epoch 1: {body}"
        );

        // Removing the other device is a revocation: the epoch moves and is persisted.
        let (status, body) = send(
            fixture.app(),
            delete_bearer(&format!("/fleet/{other_id}"), &session),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "the device is removed: {body}"
        );
        assert_eq!(
            stored_workspace(&fixture)["grant_epoch"],
            json!(2),
            "the bump is on disk"
        );

        // The grant signed at epoch 1 is refused by a closed-set code that names nothing.
        let (status, body) = send(
            fixture.app(),
            post_json_bearer(&door, &stale_grant, ping.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "a stale grant: {body}");
        assert_eq!(body["error"], json!("stale_epoch"));
        let text = body.to_string();
        assert!(
            !text.contains(&fixture.workspace_hex()),
            "no workspace id: {text}"
        );
        assert!(!text.contains(&device_id), "no device id: {text}");

        // The token minted at epoch 1 is refused too, and its answer carries no secret.
        let (status, body) =
            send(fixture.app(), post_json_bearer(&door, &token, ping.clone())).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "a stale token: {body}");
        assert_eq!(body["error"], json!("unauthorized"));
        assert!(
            !body.to_string().contains(&token),
            "the token never crosses"
        );

        // A grant minted now carries epoch 2 and is admitted.
        let (status, fresh) = send(
            fixture.app(),
            post_json_bearer("/grants", &session, grant_body()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "a fresh grant: {fresh}");
        assert_eq!(
            fresh["grant"]["grant_epoch"],
            json!(2),
            "the new grant carries the new epoch"
        );
        let fresh_grant = hex(&serde_json::to_vec(&fresh).expect("grant JSON"));
        let (status, body) = send(
            fixture.app(),
            post_json_bearer(&door, &fresh_grant, ping.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "the fresh grant admits: {body}");
        assert_eq!(body["result"], json!({}));

        // Dual-read: the same token row with the epoch field stripped is a legacy row and is admitted.
        let path = fixture._dir.join("data").join("tokens.json");
        let mut rows: Vec<Value> =
            serde_json::from_slice(&fs::read(&path).expect("the token file")).expect("JSON");
        for row in &mut rows {
            if row["id"] == json!(token_id) {
                row.as_object_mut()
                    .expect("an object")
                    .remove("grant_epoch");
            }
        }
        write_private(&path, serde_json::to_string(&rows).expect("JSON"));
        fixture.reload();
        let (status, body) =
            send(fixture.app(), post_json_bearer(&door, &token, ping.clone())).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "a legacy token row is still a credential: {body}"
        );

        // The bump survives a reload: the old grant is still stale.
        fixture.reload();
        let (status, body) = send(fixture.app(), post_json_bearer(&door, &stale_grant, ping)).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "still stale after reload: {body}"
        );
        assert_eq!(body["error"], json!("stale_epoch"));

        // Exactly one audited epoch-change row.
        let rows: Vec<Value> = audit_lines(&fixture)
            .await
            .into_iter()
            .filter(|row| row["kind"] == json!("workspace.epoch"))
            .collect();
        assert_eq!(rows.len(), 1, "one row for the one bump");
        assert_eq!(rows[0]["detail"], json!("grant_epoch 1 -> 2"));
        assert_eq!(rows[0]["actor"], json!("session"));
    }

    // --------------------------------------------------------------------------------------------
    // P4-4: router acceptance across two workspaces and across a revocation.
    // --------------------------------------------------------------------------------------------

    static ROUTER_ENV_LOCK: Mutex<()> = Mutex::new(());

    /// `SUMMRISE_P4_ROUTER` is process-wide: hold the lock for the test and clear it on drop.
    struct RouterFlag {
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    impl RouterFlag {
        fn on() -> Self {
            let lock = ROUTER_ENV_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            std::env::set_var("SUMMRISE_P4_ROUTER", "1");
            Self { _lock: lock }
        }
    }

    impl Drop for RouterFlag {
        fn drop(&mut self) {
            // Unset is the default-on state now; clearing restores it.
            std::env::remove_var("SUMMRISE_P4_ROUTER");
        }
    }

    /// One aggregate `tools/call` whose `device` argument is `device`.
    fn aggregate_call(token: &str, id: u64, device: &str) -> Request<Body> {
        post_json_bearer(
            "/mcp/all",
            token,
            json!({
                "jsonrpc": "2.0", "id": id, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "routed", "device": device}}
            }),
        )
    }

    /// Answer the console's transaction probe, then the one forwarded `files.read`.
    async fn answer_next_call(socket: &mut DeviceSocket) {
        loop {
            let frame = next_frame(socket).await;
            match frame.pointer("/mcp/params/name").and_then(Value::as_str) {
                Some("txn.begin") => {
                    answer_frame(
                        socket,
                        &frame,
                        json!({"jsonrpc": "2.0", "result": {
                            "content": [{"type": "text", "text": r#"{"txn":"p4-acceptance"}"#}],
                            "isError": false,
                        }}),
                    )
                    .await;
                }
                Some("files.read") => {
                    answer_frame(
                        socket,
                        &frame,
                        json!({"jsonrpc": "2.0", "result": {
                            "content": [{"type": "text", "text": "ok"}],
                            "isError": false,
                        }}),
                    )
                    .await;
                    return;
                }
                _ => continue,
            }
        }
    }

    /// **THE SAME NAME IN TWO WORKSPACES NEVER CROSSES.** Workspace A and workspace B each hold a
    /// device offering `files`; A's call reaches A's holder only, and neither A's answer nor A's
    /// audit ever names B's device, B's label or B's workspace id - with A's holder online or gone.
    #[tokio::test]
    async fn a_foreign_workspace_name_never_appears_in_a_body_or_audit() {
        let _flag = RouterFlag::on();
        let a = Fixture::new("router-foreign-a");
        let b = Fixture::new("router-foreign-b");
        let a_server = TestServer::start(&a.console).await;
        let b_server = TestServer::start(&b.console).await;
        let (a_id, a_token) = a.register(&signing_key(DEVICE_A_KEY)).await;
        let (b_id, b_token) = b.register(&signing_key(DEVICE_B_KEY)).await;
        let mut a_socket = open_channel(&a_server, &a_id, &a_token).await;
        let mut b_socket = open_channel(&b_server, &b_id, &b_token).await;
        let a_session = a.authenticate().await;
        let b_session = b.authenticate().await;
        // The same service name is registered in both workspaces.
        register_services(&mut a_socket, &["files"]).await;
        register_services(&mut b_socket, &["files"]).await;
        wait_for_services(&a, &a_session, &a_id, Some(&["files"])).await;
        wait_for_services(&b, &b_session, &b_id, Some(&["files"])).await;
        // B's holder carries a label only B's workspace knows.
        let (status, body) = send(
            b.app(),
            post_json_bearer(
                &format!("/fleet/{b_id}/name"),
                &b_session,
                json!({ "name": "b-foreign-desk" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "B names its device: {body}");

        let a_hex = a.workspace_hex();
        let b_hex = b.workspace_hex();
        assert_ne!(a_hex, b_hex, "two independent workspaces");
        let token = a
            .create_aggregate_token(&a_session, std::slice::from_ref(&a_id))
            .await;

        // A resolves its own holder: the call is forwarded once.
        let http = send(a.app(), aggregate_call(&token, 1, "mcp://files"));
        let device_side = async {
            answer_next_call(&mut a_socket).await;
        };
        let ((status, body), ()) = tokio::join!(http, device_side);
        assert_eq!(status, StatusCode::OK, "{body}");
        // B's holder stays silent: the same name in the other workspace is not a candidate here.
        assert!(
            tokio::time::timeout(Duration::from_millis(250), next_frame(&mut b_socket))
                .await
                .is_err(),
            "B's holder received A's call"
        );
        let rows: Vec<Value> = audit_lines(&a)
            .await
            .into_iter()
            .filter(|row| row["kind"] == json!("mcp"))
            .collect();
        assert_eq!(rows.len(), 1, "one call row at A: {rows:?}");
        assert_eq!(rows[0]["device_id"], json!(a_id));
        let everything = format!("{body} {rows:?}");
        for foreign in [b_id.as_str(), b_hex.as_str(), "b-foreign-desk"] {
            assert!(
                !everything.contains(foreign),
                "foreign {foreign} crossed into A: {everything}"
            );
        }

        // With A's holder gone, the name is unknown at A - the answer and the row still name no B fact.
        drop(a_socket);
        wait_for_services(&a, &a_session, &a_id, None).await;
        let (status, body) = send(a.app(), aggregate_call(&token, 2, "mcp://files")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        let rows: Vec<Value> = audit_lines(&a)
            .await
            .into_iter()
            .filter(|row| row["kind"] == json!("denied"))
            .collect();
        assert_eq!(rows.len(), 1, "one denial row at A: {rows:?}");
        assert_eq!(rows[0]["detail"], json!("unknown_device"));
        let everything = format!("{body} {rows:?}");
        for foreign in [b_id.as_str(), b_hex.as_str(), "b-foreign-desk"] {
            assert!(
                !everything.contains(foreign),
                "foreign {foreign} crossed into A: {everything}"
            );
        }
    }

    /// **A STALE EPOCH KEEPS ONE ROW AND NO DEVICE CALL.** Revoking a device bumps the workspace
    /// epoch; an aggregate token minted before it is refused at the door before any forward, with
    /// exactly one console row - the same answer the pre-router arm gave.
    #[tokio::test]
    async fn a_stale_epoch_refusal_keeps_one_pass_and_one_row() {
        let _flag = RouterFlag::on();
        let fixture = Fixture::new("p4-stale-epoch");
        let (device_id, device_token) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
        let (other_id, _) = fixture.register(&signing_key(DEVICE_B_KEY)).await;
        let server = TestServer::start(&fixture.console).await;
        let mut socket = open_channel(&server, &device_id, &device_token).await;
        // The connect path subscribes to the journal first.
        let welcome = tokio::time::timeout(Duration::from_secs(3), socket.next())
            .await
            .expect("a device channel is opened")
            .expect("the socket stays open")
            .expect("a frame");
        assert!(
            format!("{welcome:?}").contains("events"),
            "the connect path subscribes first: {welcome:?}"
        );
        let session = fixture.authenticate().await;
        let aggregate = fixture
            .create_aggregate_token(&session, std::slice::from_ref(&device_id))
            .await;

        // Removing the other device is the revocation: the epoch this token was minted at is stale.
        let (status, body) = send(
            fixture.app(),
            delete_bearer(&format!("/fleet/{other_id}"), &session),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "the device is removed: {body}"
        );

        let (status, body) =
            send(fixture.app(), aggregate_call(&aggregate, 1, "mcp://files")).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "a stale token: {body}");
        assert_eq!(body["error"], json!("unauthorized"));
        // A credential refusal is a denial line, not an audit line: read the door's own record.
        let (status, denials) =
            send(fixture.app(), get_bearer("/denials?limit=50", &session)).await;
        assert_eq!(status, StatusCode::OK, "the denial log reads: {denials}");
        let stale: Vec<Value> = denials
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|row| row["detail"] == json!("stale_epoch"))
            .collect();
        assert_eq!(
            stale.len(),
            1,
            "exactly one row for the one refusal: {stale:?}; all denials: {denials}; body: {body}"
        );
        // No device call: the credential was refused before the router or a forward. Bookkeeping
        // frames (journal events) are not calls, so drain them for the whole window.
        let call = tokio::time::timeout(Duration::from_millis(250), async {
            loop {
                let frame = next_frame(&mut socket).await;
                if frame.pointer("/mcp/method").and_then(Value::as_str) == Some("tools/call") {
                    return frame;
                }
            }
        })
        .await;
        assert!(
            call.is_err(),
            "the stale refusal reached the device: {:?}",
            call.ok()
        );
    }

    // --------------------------------------------------------------------------------------------
    // C4-6 observability: the epoch and control counters are the delivery ledger's, not constants.
    // --------------------------------------------------------------------------------------------

    /// Send a device status advert: the host report plus the control-state capability and the epoch
    /// pin this device has applied. The console reads all three from one unsolicited frame.
    async fn send_status(socket: &mut DeviceSocket, epoch: u64) {
        socket
            .send(WsMessage::Text(
                json!({
                    "host": { "machine": "workshop", "caps": [] },
                    "features": { "control_state": 1 },
                    "epoch": epoch,
                })
                .to_string(),
            ))
            .await
            .expect("the status frame is sent");
    }

    /// Wait until `/fleet` serves `epoch` for the device, then return its row.
    async fn wait_for_device_epoch(
        fixture: &Fixture,
        session: &str,
        device_id: &str,
        epoch: u64,
    ) -> Value {
        for _ in 0..100 {
            let (status, fleet) = send(fixture.app(), get_bearer("/fleet", session)).await;
            assert_eq!(status, StatusCode::OK, "the fleet reads: {fleet}");
            if let Some(row) = fleet
                .as_array()
                .and_then(|rows| rows.iter().find(|row| row["id"] == json!(device_id)))
            {
                if row["epoch"] == json!(epoch) {
                    return row.clone();
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the device's epoch never became {epoch}");
    }

    /// Wait until `/health` serves exactly these control counts.
    async fn wait_for_control_counts(fixture: &Fixture, pending: u64, stuck: u64) {
        for _ in 0..200 {
            let (status, health) = send(fixture.app(), get("/health")).await;
            assert_eq!(status, StatusCode::OK, "health reads: {health}");
            if health["control_pending"] == json!(pending)
                && health["control_stuck"] == json!(stuck)
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the control counts never became pending={pending} stuck={stuck}");
    }

    /// Register two devices in this workspace, open A's channel advertising control state at epoch 1,
    /// then bump the workspace epoch to 2 by removing B. Returns A's socket, its id and the session.
    async fn a_capable_device_behind_the_bumped_epoch(
        fixture: &Fixture,
    ) -> (DeviceSocket, String, String) {
        let (a_id, token) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
        let (b_id, _) = fixture.register(&signing_key(DEVICE_B_KEY)).await;
        let server = TestServer::start(&fixture.console).await;
        let session = fixture.authenticate().await;
        let mut socket = open_channel(&server, &a_id, &token).await;
        send_status(&mut socket, 1).await;
        wait_for_device_epoch(fixture, &session, &a_id, 1).await;
        let (status, body) = send(
            fixture.app(),
            delete_bearer(&format!("/fleet/{b_id}"), &session),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "the bump: {body}");
        wait_for_control_counts(fixture, 1, 0).await;
        (socket, a_id, session)
    }

    /// C4-6: the fleet row carries the epoch the device reported applying and says whether the
    /// console still owes it one - never inventing an epoch or a confirmation moment it never saw.
    #[tokio::test]
    async fn a_device_view_shows_the_applied_epoch_and_pending_flag() {
        let fixture = Fixture::new("fleet-epoch");
        let (mut socket, a_id, session) = a_capable_device_behind_the_bumped_epoch(&fixture).await;

        let row = wait_for_device_epoch(&fixture, &session, &a_id, 1).await;
        assert_eq!(
            row["control_pending"],
            json!(true),
            "the bump is not applied yet: {row}"
        );
        assert!(
            row.get("epoch_confirmed_at_ms").is_none(),
            "an unconfirmed epoch has no moment, and zero would be invented: {row}"
        );

        send_status(&mut socket, 2).await;
        let row = wait_for_device_epoch(&fixture, &session, &a_id, 2).await;
        assert_eq!(
            row["control_pending"],
            json!(false),
            "the ack delivered it: {row}"
        );
    }

    /// C4-6: the control counters are the ledger's, not constants: an owed fact counts pending, the
    /// same fact counts stuck once it waits past the 60 s gate, and the device's ack clears both.
    #[tokio::test]
    async fn a_stuck_control_fact_is_counted_and_a_delivered_one_is_not() {
        let fixture = Fixture::new("control-counters");
        let (mut socket, _a_id, _session) =
            a_capable_device_behind_the_bumped_epoch(&fixture).await;

        // The gate is measured from when the fact became owed, on the console's clock.
        fixture.clock.fetch_add(61_000, Ordering::Relaxed);
        wait_for_control_counts(&fixture, 1, 1).await;

        send_status(&mut socket, 2).await;
        wait_for_control_counts(&fixture, 0, 0).await;
    }

    /// C4-6: a refusal row is a closed code and nothing else. The denial log sits on the operator's
    /// side of the door, but an unauthenticated caller's attempt wrote it, so it may carry no device,
    /// workspace, principal or epoch number - only the code the wire answer already gave.
    #[tokio::test]
    async fn a_refusal_audit_row_carries_the_code_and_no_id_or_epoch_number() {
        let fixture = Fixture::new("refusal-redaction");
        let (device_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
        let (other_id, _) = fixture.register(&signing_key(DEVICE_B_KEY)).await;
        let session = fixture.authenticate().await;
        let aggregate = fixture
            .create_aggregate_token(&session, std::slice::from_ref(&device_id))
            .await;
        // Removing B is a revocation: the workspace epoch moves and the token minted before it is stale.
        let (status, body) = send(
            fixture.app(),
            delete_bearer(&format!("/fleet/{other_id}"), &session),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "the bump: {body}");
        let epoch = stored_workspace(&fixture)["grant_epoch"]
            .as_u64()
            .expect("the workspace carries an epoch number");
        assert!(epoch > 1, "the bump is a new epoch: {epoch}");
        let workspace = fixture.workspace_hex();

        let (status, body) =
            send(fixture.app(), aggregate_call(&aggregate, 1, "mcp://files")).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "a stale token: {body}");
        assert_eq!(
            body["error"],
            json!("unauthorized"),
            "the wire names no reason: {body}"
        );

        let (status, denials) =
            send(fixture.app(), get_bearer("/denials?limit=50", &session)).await;
        assert_eq!(status, StatusCode::OK, "the denial log reads: {denials}");
        let rows: Vec<Value> = denials
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|row| row["detail"] == json!("stale_epoch"))
            .collect();
        assert_eq!(
            rows.len(),
            1,
            "exactly one row for the one refusal: {denials}"
        );
        let row = &rows[0];
        assert_eq!(row["kind"], json!("denied"), "{row}");
        assert_eq!(
            row["detail"],
            json!("stale_epoch"),
            "the code is the whole detail: {row}"
        );
        // No id: the refusal named no device, token or principal, so the row cannot either.
        for absent in [
            "device_id",
            "token_id",
            "actor",
            "caller",
            "txn",
            "trace",
            "tool",
            "machine_seq",
        ] {
            assert!(row.get(absent).is_none(), "the row carries {absent}: {row}");
        }
        // No epoch number, under any name or as any field's value.
        for (key, value) in row.as_object().expect("a JSON object") {
            assert!(
                !key.contains("epoch"),
                "the row names an epoch field {key}: {row}"
            );
            assert_ne!(
                value,
                &json!(epoch),
                "field {key} carries the epoch number: {row}"
            );
        }
        let text = row.to_string();
        for secret in [
            device_id.as_str(),
            other_id.as_str(),
            workspace.as_str(),
            session.as_str(),
        ] {
            assert!(!text.contains(secret), "the row names {secret}: {row}");
        }
    }
}

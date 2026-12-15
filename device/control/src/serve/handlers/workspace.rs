//! The workspace profile, its mesh record, device grants, the service ACL and the
//! cross-workspace shares (`/workspace*`).
//!
//! Ported from the console's `http/workspace/{core,grants,services}.rs`: the caller is the
//! entry-verified principal, every write takes the workspace write lock and the admin rung, the
//! stores persist into the control directory and the audit rows are the console's (`actor` is
//! the verified principal's role label, never a request field). The console's session/channel
//! hooks are gone: an epoch bump publishes its control fact through the role and there are no
//! sessions to drop.

use axum::extract::State;
use axum::Json;
use summrise_protocol::ServiceName;

use crate::workspace::{
    MeshRecordError, PolicyError, Principal, Workspace, WorkspaceId, WorkspacePolicy,
    WS_DEVICE_DENIED,
};

use super::super::error::ApiError;
use super::super::state::{ControlCaller, ControlState};
use super::super::wire::{
    audit_device_id, DeviceGrant, ServiceAclRequest, SetMesh, SetPolicy, ShareRequest,
    ShareRevokeRequest,
};
use super::{deny, record};

/// The grant list's bound. `workspace.json` is written whole on every change, so the list is
/// capped rather than allowed to grow with whatever an operator types.
pub const MAX_WORKSPACE_GRANTS: usize = 64;

/// The most service ACL rows one workspace may record.
const MAX_WORKSPACE_SERVICE_GRANTS: usize = 64;

/// The most cross-workspace shares one workspace may record.
const MAX_WORKSPACE_SHARES: usize = 32;

/// The workspace as the page reads it: the profile in force (an explicit choice or the
/// principal-count default), the count it was computed from, and the explicit grants.
#[derive(serde::Serialize)]
pub struct WorkspaceView {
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
#[derive(serde::Serialize)]
struct ServiceGrantView {
    device_id: String,
    service: String,
}

/// One share on the wire: its opaque revocation id and what it admits.
#[derive(serde::Serialize)]
struct ShareView {
    id: String,
    device_id: String,
    service: String,
}

/// The view of one workspace record.
pub fn workspace_view(workspace: &Workspace) -> WorkspaceView {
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

/// The workspace's mesh record as the admin API answers it: not configured, or the broker and
/// the pins a client would trust. Pins are public keys, so naming them is safe.
#[derive(serde::Serialize)]
pub struct WorkspaceMeshView {
    configured: bool,
    broker: Option<String>,
    pins: Vec<String>,
}

fn workspace_mesh_view(mesh: Option<&crate::workspace::MeshTrust>) -> WorkspaceMeshView {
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

/// The admin guard shared by the workspace writes: an admin of this workspace may administer;
/// a member or operator gets the audited closed `workspace_policy_denied`.
async fn require_admin(state: &ControlState, caller: &ControlCaller) -> Result<(), ApiError> {
    caller.require_admin(state).await
}

/// `GET /workspace`: any authenticated member reads the profile and grants.
pub async fn read_workspace(
    State(state): State<ControlState>,
    _caller: ControlCaller,
) -> Json<WorkspaceView> {
    Json(workspace_view(&state.workspace()))
}

/// `POST /workspace/policy`: an admin sets the profile explicitly.
pub async fn set_workspace_policy(
    State(state): State<ControlState>,
    caller: ControlCaller,
    Json(request): Json<SetPolicy>,
) -> Result<Json<WorkspaceView>, ApiError> {
    // Strict: the two stored names exactly, no case folding and no synonyms.
    let policy = match request.policy.as_str() {
        "open" => WorkspacePolicy::Open,
        "strict" => WorkspacePolicy::Strict,
        _ => {
            return Err(deny(&state, None, ApiError::bad_request("invalid_policy")).await);
        }
    };
    require_admin(&state, &caller).await?;
    let principal = caller.principal();
    let _write = state.role().workspace_write.lock().await;
    let mut workspace = state.workspace();
    let control_dir = state.role().control_dir.clone();
    let now = state.now_ms();
    match workspace
        .set_policy(&principal, policy, &control_dir, now, state.audit())
        .await
    {
        Ok(_) => {
            *state
                .role()
                .workspace
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => {
            Err(deny(&state, None, ApiError::forbidden("workspace_policy_denied")).await)
        }
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-control: the workspace policy was not persisted: {source}");
            Err(deny(
                &state,
                None,
                ApiError::internal_code("workspace_persist_failed"),
            )
            .await)
        }
    }
}

/// `GET /workspace/mesh`: any member reads the record devices are provisioned from.
pub async fn read_workspace_mesh(
    State(state): State<ControlState>,
    _caller: ControlCaller,
) -> Json<WorkspaceMeshView> {
    Json(workspace_mesh_view(state.workspace().mesh.as_ref()))
}

/// `POST /workspace/mesh`: an admin writes the one record devices are provisioned from.
pub async fn set_workspace_mesh(
    State(state): State<ControlState>,
    caller: ControlCaller,
    Json(request): Json<SetMesh>,
) -> Result<Json<WorkspaceMeshView>, ApiError> {
    require_admin(&state, &caller).await?;
    let principal = caller.principal();
    let _write = state.role().workspace_write.lock().await;
    let mut workspace = state.workspace();
    let control_dir = state.role().control_dir.clone();
    let now = state.now_ms();
    match workspace
        .set_mesh(
            &principal,
            &request.broker,
            &request.pins,
            &control_dir,
            now,
            state.audit(),
        )
        .await
    {
        Ok(_) => {
            *state
                .role()
                .workspace
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = workspace.clone();
            Ok(Json(workspace_mesh_view(workspace.mesh.as_ref())))
        }
        Err(MeshRecordError::NotAdmin) => {
            Err(deny(&state, None, ApiError::forbidden("workspace_policy_denied")).await)
        }
        Err(MeshRecordError::Invalid(code)) => {
            Err(deny(&state, None, ApiError::bad_request(code)).await)
        }
        Err(MeshRecordError::Persist(source)) => {
            eprintln!("summrise-control: the workspace mesh record was not persisted: {source}");
            Err(deny(
                &state,
                None,
                ApiError::internal_code("workspace_persist_failed"),
            )
            .await)
        }
    }
}

/// `DELETE /workspace/mesh`: an admin clears the record.
pub async fn clear_workspace_mesh(
    State(state): State<ControlState>,
    caller: ControlCaller,
) -> Result<Json<WorkspaceMeshView>, ApiError> {
    require_admin(&state, &caller).await?;
    let principal = caller.principal();
    let _write = state.role().workspace_write.lock().await;
    let mut workspace = state.workspace();
    let control_dir = state.role().control_dir.clone();
    let now = state.now_ms();
    match workspace
        .clear_mesh(&principal, &control_dir, now, state.audit())
        .await
    {
        Ok(_) => {
            *state
                .role()
                .workspace
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = workspace.clone();
            Ok(Json(workspace_mesh_view(workspace.mesh.as_ref())))
        }
        Err(MeshRecordError::NotAdmin) => {
            Err(deny(&state, None, ApiError::forbidden("workspace_policy_denied")).await)
        }
        Err(MeshRecordError::Invalid(code)) => {
            Err(deny(&state, None, ApiError::bad_request(code)).await)
        }
        Err(MeshRecordError::Persist(source)) => {
            eprintln!("summrise-control: the workspace mesh record was not cleared: {source}");
            Err(deny(
                &state,
                None,
                ApiError::internal_code("workspace_persist_failed"),
            )
            .await)
        }
    }
}

/// `POST /workspace/grants`: an admin records an explicit grant for one device of this workspace.
pub async fn grant_workspace_device(
    State(state): State<ControlState>,
    caller: ControlCaller,
    Json(request): Json<DeviceGrant>,
) -> Result<Json<WorkspaceView>, ApiError> {
    require_admin(&state, &caller).await?;
    let principal = caller.principal();
    // Strict: canonical lowercase 32-byte hex is the only form the audit may record.
    let Some(device_id) = audit_device_id(&request.device_id) else {
        return Err(deny(&state, None, ApiError::bad_request("invalid_device_id")).await);
    };
    // Only a device this workspace owns can be granted: a foreign id is refused with a bare
    // wire code and no device content.
    if let Err(error) = state.device_for(&principal, &device_id, WS_DEVICE_DENIED) {
        return Err(deny(&state, Some(&device_id), error).await);
    }
    let _write = state.role().workspace_write.lock().await;
    let mut workspace = state.workspace();
    if workspace.granted.len() >= MAX_WORKSPACE_GRANTS && !workspace.has_grant(&device_id) {
        return Err(deny(
            &state,
            Some(&device_id),
            ApiError::bad_request("grant_limit_reached"),
        )
        .await);
    }
    let control_dir = state.role().control_dir.clone();
    let now = state.now_ms();
    match workspace
        .grant_device(&principal, &device_id, &control_dir, now, state.audit())
        .await
    {
        Ok(_) => {
            *state
                .role()
                .workspace
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => {
            Err(deny(&state, None, ApiError::forbidden("workspace_policy_denied")).await)
        }
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-control: the workspace grant was not persisted: {source}");
            Err(deny(
                &state,
                None,
                ApiError::internal_code("workspace_persist_failed"),
            )
            .await)
        }
    }
}

/// `POST /workspace/grants/revoke`: an admin removes one device's explicit grant.
pub async fn revoke_workspace_device(
    State(state): State<ControlState>,
    caller: ControlCaller,
    Json(request): Json<DeviceGrant>,
) -> Result<Json<WorkspaceView>, ApiError> {
    require_admin(&state, &caller).await?;
    let principal = caller.principal();
    let Some(device_id) = audit_device_id(&request.device_id) else {
        return Err(deny(&state, None, ApiError::bad_request("invalid_device_id")).await);
    };
    let _write = state.role().workspace_write.lock().await;
    let mut workspace = state.workspace();
    let control_dir = state.role().control_dir.clone();
    let now = state.now_ms();
    match workspace
        .revoke_device(&principal, &device_id, &control_dir, now, state.audit())
        .await
    {
        Ok(_) => {
            *state
                .role()
                .workspace
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => {
            Err(deny(&state, None, ApiError::forbidden("workspace_policy_denied")).await)
        }
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-control: the workspace grant revoke was not persisted: {source}");
            Err(deny(
                &state,
                None,
                ApiError::internal_code("workspace_persist_failed"),
            )
            .await)
        }
    }
}

/// The one validated `(device, service)` pair a service-ACL write names.
async fn service_acl_target(
    state: &ControlState,
    principal: &Principal,
    device_id: &str,
    service: &str,
) -> Result<(String, ServiceName), ApiError> {
    let Some(device_id) = audit_device_id(device_id) else {
        return Err(deny(state, None, ApiError::bad_request("invalid_device_id")).await);
    };
    let Ok(service) = ServiceName::parse(service) else {
        return Err(deny(state, None, ApiError::bad_request("invalid_service")).await);
    };
    if let Err(error) = state.device_for(principal, &device_id, WS_DEVICE_DENIED) {
        return Err(deny(state, Some(&device_id), error).await);
    }
    Ok((device_id, service))
}

/// `POST /workspace/services`: an admin narrows the same-workspace default with one ACL row.
pub async fn grant_workspace_service(
    State(state): State<ControlState>,
    caller: ControlCaller,
    Json(request): Json<ServiceAclRequest>,
) -> Result<Json<WorkspaceView>, ApiError> {
    require_admin(&state, &caller).await?;
    let principal = caller.principal();
    let (device_id, service) =
        service_acl_target(&state, &principal, &request.device_id, &request.service).await?;
    let _write = state.role().workspace_write.lock().await;
    let mut workspace = state.workspace();
    if workspace.service_grants.len() >= MAX_WORKSPACE_SERVICE_GRANTS
        && !workspace.has_service_grant(&device_id, service.as_str())
    {
        return Err(deny(
            &state,
            Some(&device_id),
            ApiError::bad_request("grant_limit_reached"),
        )
        .await);
    }
    let control_dir = state.role().control_dir.clone();
    let now = state.now_ms();
    match workspace
        .grant_service(
            &principal,
            &device_id,
            service.as_str(),
            &control_dir,
            now,
            state.audit(),
        )
        .await
    {
        Ok(_) => {
            *state
                .role()
                .workspace
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => {
            Err(deny(&state, None, ApiError::forbidden("workspace_policy_denied")).await)
        }
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-control: the service grant was not persisted: {source}");
            Err(deny(
                &state,
                None,
                ApiError::internal_code("workspace_persist_failed"),
            )
            .await)
        }
    }
}

/// `POST /workspace/services/revoke`: an admin removes one ACL row.
pub async fn revoke_workspace_service(
    State(state): State<ControlState>,
    caller: ControlCaller,
    Json(request): Json<ServiceAclRequest>,
) -> Result<Json<WorkspaceView>, ApiError> {
    require_admin(&state, &caller).await?;
    let principal = caller.principal();
    let (device_id, service) =
        service_acl_target(&state, &principal, &request.device_id, &request.service).await?;
    let _write = state.role().workspace_write.lock().await;
    let mut workspace = state.workspace();
    let control_dir = state.role().control_dir.clone();
    let now = state.now_ms();
    match workspace
        .revoke_service(
            &principal,
            &device_id,
            service.as_str(),
            &control_dir,
            now,
            state.audit(),
        )
        .await
    {
        Ok(_) => {
            *state
                .role()
                .workspace
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => {
            Err(deny(&state, None, ApiError::forbidden("workspace_policy_denied")).await)
        }
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-control: the service grant was not persisted: {source}");
            Err(deny(
                &state,
                None,
                ApiError::internal_code("workspace_persist_failed"),
            )
            .await)
        }
    }
}

/// The peer workspace a share names: a canonical id that is not this workspace.
fn share_peer(state: &ControlState, value: &str) -> Result<WorkspaceId, ApiError> {
    match WorkspaceId::from_hex(value) {
        Some(peer) if peer != state.workspace_id() => Ok(peer),
        // A malformed id and a share to oneself are the same refusal: neither names a peer.
        _ => Err(ApiError::bad_request("invalid_peer")),
    }
}

/// `POST /workspace/shares`: an admin records one explicit cross-workspace share.
pub async fn share_workspace_service(
    State(state): State<ControlState>,
    caller: ControlCaller,
    Json(request): Json<ShareRequest>,
) -> Result<Json<WorkspaceView>, ApiError> {
    require_admin(&state, &caller).await?;
    let principal = caller.principal();
    let peer = match share_peer(&state, &request.peer) {
        Ok(peer) => peer,
        Err(error) => return Err(deny(&state, None, error).await),
    };
    let (device_id, service) =
        service_acl_target(&state, &principal, &request.device_id, &request.service).await?;
    let _write = state.role().workspace_write.lock().await;
    let mut workspace = state.workspace();
    let already = workspace.shares.iter().any(|share| {
        share.peer == peer && share.device_id == device_id && share.service == service.as_str()
    });
    if workspace.shares.len() >= MAX_WORKSPACE_SHARES && !already {
        return Err(deny(
            &state,
            Some(&device_id),
            ApiError::bad_request("share_limit_reached"),
        )
        .await);
    }
    let control_dir = state.role().control_dir.clone();
    let now = state.now_ms();
    match workspace
        .share_service(
            &principal,
            peer,
            &device_id,
            service.as_str(),
            &control_dir,
            now,
            state.audit(),
        )
        .await
    {
        Ok(_) => {
            *state
                .role()
                .workspace
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => {
            Err(deny(&state, None, ApiError::forbidden("workspace_policy_denied")).await)
        }
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-control: the share was not persisted: {source}");
            Err(deny(
                &state,
                None,
                ApiError::internal_code("workspace_persist_failed"),
            )
            .await)
        }
    }
}

/// `POST /workspace/shares/revoke`: an admin revokes one share by its opaque id.
pub async fn revoke_workspace_share(
    State(state): State<ControlState>,
    caller: ControlCaller,
    Json(request): Json<ShareRevokeRequest>,
) -> Result<Json<WorkspaceView>, ApiError> {
    require_admin(&state, &caller).await?;
    let principal = caller.principal();
    if request.id.len() != 16
        || !request
            .id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        return Err(deny(&state, None, ApiError::bad_request("invalid_share_id")).await);
    }
    let _write = state.role().workspace_write.lock().await;
    let mut workspace = state.workspace();
    let control_dir = state.role().control_dir.clone();
    let now = state.now_ms();
    match workspace
        .revoke_share(&principal, &request.id, &control_dir, now, state.audit())
        .await
    {
        Ok(_) => {
            *state
                .role()
                .workspace
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => {
            Err(deny(&state, None, ApiError::forbidden("workspace_policy_denied")).await)
        }
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-control: the share was not persisted: {source}");
            Err(deny(
                &state,
                None,
                ApiError::internal_code("workspace_persist_failed"),
            )
            .await)
        }
    }
}

/// A no-op reference so the `record` helper stays reachable for this module's sibling handler
/// tests; the workspace writes are audited by the store's own rows.
#[allow(dead_code)]
async fn _unused_record(state: &ControlState) {
    record(state, "noop", None, axum::http::StatusCode::OK, None).await;
}

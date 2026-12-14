//! The workspace profile, its mesh record, and the guards and views every workspace route shares.
//!
//! Split from `http/workspace.rs` (its second cut): the `/workspace*` handlers, the `WorkspaceView`
//! and `WorkspaceMeshView` wire shapes, and the `admin_principal` / `require_admin` /
//! `require_operator` guards. The handlers and guards are re-exported by `http/workspace.rs`, so
//! the router keeps reading `workspace::<handler>` and the later families import the guards from
//! there; the views stay reachable for the handlers that still live in the parent.

use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::workspace::{
    MeshRecordError, MeshTrust, PolicyError, Principal, Workspace, WorkspaceId, WorkspacePolicy,
};

use super::super::{lock, ApiError, AppState, OperatorSession};

/// The grant list's bound. `workspace.json` is written whole on every change, so the list is capped
/// rather than allowed to grow with whatever an operator types.
pub(super) const MAX_WORKSPACE_GRANTS: usize = 64;

/// The workspace as the page reads it: the profile in force (an explicit choice or the
/// principal-count default), the count it was computed from, and the explicit grants.
#[derive(Serialize)]
pub(crate) struct WorkspaceView {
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

pub(super) fn workspace_view(workspace: &Workspace) -> WorkspaceView {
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

pub(crate) async fn admin_principal(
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
pub(crate) async fn require_admin(app: &AppState, principal: &Principal) -> Result<(), ApiError> {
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
pub(crate) async fn require_operator(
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
pub(crate) async fn read_workspace(
    State(app): State<AppState>,
    _: OperatorSession,
) -> Json<WorkspaceView> {
    Json(workspace_view(&app.workspace()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SetPolicy {
    policy: String,
}

/// `POST /workspace/policy`: an admin sets the profile explicitly. The stored value wins over the
/// principal-count default from then on, so a workspace never silently flips profile.
pub(crate) async fn set_workspace_policy(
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
pub(crate) struct WorkspaceMeshView {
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
pub(crate) async fn read_workspace_mesh(
    State(app): State<AppState>,
    _: OperatorSession,
) -> Json<WorkspaceMeshView> {
    Json(workspace_mesh_view(app.workspace().mesh.as_ref()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SetMesh {
    broker: String,
    #[serde(default)]
    pins: Vec<String>,
}

/// `POST /workspace/mesh`: an admin writes the one record devices are provisioned from. The
/// record has no insecure escape - a public plaintext broker is refused by the mesh policy.
pub(crate) async fn set_workspace_mesh(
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
pub(crate) async fn clear_workspace_mesh(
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

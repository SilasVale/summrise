//! Device grants: the explicit per-device admission rows of this workspace.
//!
//! Split from `http/workspace.rs` (its last cut): the grant and revoke routes, their shared
//! request shape, and the limit check the grant reads. `http/workspace.rs` re-exports the
//! handlers, so the router keeps reading `workspace::grant_workspace_device` and
//! `workspace::revoke_workspace_device`; the admin guard and the workspace view come from its
//! `workspace/core.rs` facade.

use axum::extract::State;
use axum::Json;
use serde::Deserialize;

use crate::workspace::{PolicyError, WS_DEVICE_DENIED};

use super::super::{audit_device_id, lock, ApiError, AppState, OperatorSession};
use super::admin_principal;
use super::core::{workspace_view, WorkspaceView, MAX_WORKSPACE_GRANTS};

/// The one request shape of both grant routes: the device id, and nothing else.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeviceGrant {
    device_id: String,
}

/// `POST /workspace/grants`: an admin records an explicit grant for one device of this workspace.
/// Under `strict` that grant is what admits the device; under `open` it changes nothing yet.
pub(crate) async fn grant_workspace_device(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<DeviceGrant>,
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

/// `POST /workspace/grants/revoke`: an admin removes one device's explicit grant.
///
/// No registry lookup: a grant can outlive the machine it names (`DELETE /fleet/:id` forgets the
/// device but leaves the row), and this route is the cleanup path for that row. The epoch is
/// deliberately not bumped; the setter's note says why.
pub(crate) async fn revoke_workspace_device(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<DeviceGrant>,
) -> Result<Json<WorkspaceView>, ApiError> {
    let principal = admin_principal(&app, &session).await?;
    let Some(device_id) = audit_device_id(&request.device_id) else {
        return Err(app
            .deny(None, ApiError::bad_request("invalid_device_id"))
            .await);
    };
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    match workspace
        .revoke_device(&principal, &device_id, &app.data, (app.now)(), &app.audit)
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
            eprintln!("summrise-console: the workspace grant revoke was not persisted: {source}");
            Err(app
                .deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await)
        }
    }
}

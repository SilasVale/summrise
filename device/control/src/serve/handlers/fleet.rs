//! The fleet device administration routes (`/fleet`, `/fleet/:id/name`,
//! `/fleet/:id/connections*`, `DELETE /fleet/:id`).
//!
//! Ported from the console's `http/fleet.rs` and `http/fleet_views.rs`: the registry rows are
//! the control role's `devices`, connections its `connections`, and the live facts (online,
//! services, version, host, update, retry note, last frame/left) come from the injected
//! [`Presence`](super::super::state::Presence) seam and the day counts from [`FleetDay`].
//! Removing a device is the control role's one removal path: registry row forgotten, tokens
//! revoked, workspace epoch bumped (persisted), mesh peer appended to the signed revocation
//! snapshot under the pre-bump epoch, control facts published and the subkey reloaded
//! best-effort.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;

use crate::devices::RegisterError;
use crate::role::RemoveError;
use crate::workspace::WS_DEVICE_DENIED;

use super::super::error::ApiError;
use super::super::state::{ControlCaller, ControlState, DayView, PresenceFacts, RetryFacts};
use super::super::wire::RenameDevice;

/// One registered device as the operator's list sees it: the registry's facts plus the presence
/// facts. Members only the console's channel/audit windows could fill (`last_outage`,
/// `channel_activity`, the C4 delivery fields) are omitted, exactly as the console omitted them
/// when absent.
#[derive(serde::Serialize)]
pub struct DeviceView {
    pub id: String,
    pub public_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub registered_at_ms: u64,
    pub last_seen_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub today: Option<DayView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_frame_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_left_ms: Option<u64>,
    pub online: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_attempt: Option<RetryView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update: Option<serde_json::Value>,
}

/// How the attempt before the last one ended, when the device said so.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct RetryView {
    pub attempts: u8,
    pub reason: String,
}

impl From<RetryFacts> for RetryView {
    fn from(facts: RetryFacts) -> Self {
        RetryView {
            attempts: facts.attempts,
            reason: facts.reason,
        }
    }
}

/// Build one device row from the registry row and the presence seam, matching the console's
/// list row (minus the channel/audit-only members).
fn device_view(
    state: &ControlState,
    device: &crate::devices::Device,
    facts: &PresenceFacts,
) -> DeviceView {
    let workspace = state.workspace_id();
    DeviceView {
        online: facts.online,
        services: facts.services.clone(),
        // The live channel wins; the registry's last announced version is the offline answer.
        version: facts
            .version
            .clone()
            .or_else(|| device.last_version.clone()),
        host: facts.host.clone(),
        update: facts.update.clone(),
        name: device.name.clone(),
        last_attempt: facts.last_attempt.clone().map(RetryView::from),
        today: state.fleet_day().day(&workspace, &device.id),
        last_left_ms: facts.last_left_ms,
        last_frame_ms: facts.last_frame_ms,
        id: device.id.clone(),
        public_key: device.public_key.clone(),
        registered_at_ms: device.registered_at_ms,
        last_seen_ms: device.last_seen_ms,
    }
}

/// `GET /fleet`: the registry as the operator's machines list sees it.
pub async fn list_devices(
    State(state): State<ControlState>,
    caller: ControlCaller,
) -> Json<Vec<DeviceView>> {
    let principal = caller.principal();
    let devices = state
        .role()
        .devices
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .list_for(&principal.workspace);
    let rows = devices
        .iter()
        .map(|device| {
            let facts = state.presence().facts(&principal.workspace, &device.id);
            device_view(&state, device, &facts)
        })
        .collect();
    Json(rows)
}

/// `POST /fleet/:id/name`: the operator's label for a machine, or `null` to clear it.
pub async fn rename_device(
    State(state): State<ControlState>,
    Path(device_id): Path<String>,
    caller: ControlCaller,
    Json(body): Json<RenameDevice>,
) -> Result<Json<DeviceView>, ApiError> {
    let name = match body.name {
        Some(name) => {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                None
            } else if trimmed.len() > 64 || trimmed.chars().any(|c| c.is_control()) {
                return Err(ApiError::bad_request("invalid_name"));
            } else {
                Some(trimmed.to_owned())
            }
        }
        None => None,
    };

    let principal = caller.principal();
    let renamed = {
        let mut devices = state
            .role()
            .devices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        devices
            .rename_for(&device_id, name, &principal.workspace)
            .map_err(|error| match error {
                RegisterError::WorkspaceDenied(code) => ApiError::forbidden(code),
                _ => ApiError::bad_request("registry_unwritable"),
            })?
    };
    let Some(device) = renamed else {
        return Err(ApiError::not_found("no_such_device"));
    };

    // The page holds this row: the registry changed, so publish the invalidation now.
    state.audit().fleet_changed();
    // Not a device action: the label lives in this hub's registry, so it earns no audit row.

    // The rename answers with the row the page replaces, the same shape the list serves.
    let facts = state.presence().facts(&principal.workspace, &device.id);
    Ok(Json(device_view(&state, &device, &facts)))
}

/// `GET /fleet/:id/connections`: this device's saved terminal presets.
pub async fn list_connections(
    State(state): State<ControlState>,
    Path(device_id): Path<String>,
    caller: ControlCaller,
) -> Result<Json<Vec<crate::connections::Connection>>, ApiError> {
    state.device_for(&caller.principal(), &device_id, WS_DEVICE_DENIED)?;
    let connections = state
        .role()
        .connections
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .list(&device_id);
    Ok(Json(connections))
}

/// `POST /fleet/:id/connections`: save one preset.
pub async fn save_connection(
    State(state): State<ControlState>,
    Path(device_id): Path<String>,
    caller: ControlCaller,
    Json(draft): Json<crate::connections::Draft>,
) -> Result<(StatusCode, Json<crate::connections::Connection>), ApiError> {
    state.device_for(&caller.principal(), &device_id, WS_DEVICE_DENIED)?;
    let saved = state
        .role()
        .connections
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .add(&device_id, draft)
        .map_err(ApiError::bad_request)?;
    Ok((StatusCode::CREATED, Json(saved)))
}

/// `DELETE /fleet/:id/connections/:connection`: forget one preset.
pub async fn remove_connection(
    State(state): State<ControlState>,
    Path((device_id, connection_id)): Path<(String, String)>,
    caller: ControlCaller,
) -> Result<StatusCode, ApiError> {
    state.device_for(&caller.principal(), &device_id, WS_DEVICE_DENIED)?;
    let removed = state
        .role()
        .connections
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(&device_id, &connection_id)
        .map_err(ApiError::bad_request)?;
    if removed {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found("no_such_connection"))
    }
}

/// `DELETE /fleet/:id`: revoke a machine. The operator's answer to a stolen or retired box.
///
/// The control role's one removal path does the whole removal: registry row forgotten, tokens
/// revoked (one `token_revoke` audit row each, console order), workspace epoch bumped and
/// persisted, mesh peer appended to the signed revocation snapshot under the pre-bump epoch,
/// epoch and revocation control facts published through the sink, and the subkey reloaded
/// best-effort for the new epoch. A device row assigned to another workspace is the closed
/// `workspace_device_denied`; an unknown id is `404 no_such_device`.
///
/// The hub's own registry row is visible in `/fleet` but cannot be removed from its own fleet:
/// a removal would append the hub node id to the signed revocation snapshot and revoke the hub
/// as a peer. The refusal is closed (`403 hub_node`) and lands **before** any token revoke,
/// epoch bump, revocation append or audit row.
pub async fn remove_device(
    State(state): State<ControlState>,
    Path(device_id): Path<String>,
    caller: ControlCaller,
) -> Result<StatusCode, ApiError> {
    if device_id == state.hub_node_id() {
        return Err(ApiError::forbidden("hub_node")
            .saying("the hub node cannot be removed from its own fleet"));
    }
    let now = state.now_ms();
    let outcome = state
        .role()
        .remove_device(&device_id, now, state.audit())
        .await
        .map_err(|error| match error {
            RemoveError::NotFound => ApiError::not_found("no_such_device"),
            RemoveError::Refused(code) if code == WS_DEVICE_DENIED => ApiError::forbidden(code),
            RemoveError::Refused(code) => ApiError::bad_request(code),
        })?;
    let _ = caller;
    let _ = outcome;
    Ok(StatusCode::NO_CONTENT)
}

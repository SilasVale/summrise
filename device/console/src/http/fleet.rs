//! The fleet device administration routes (`/fleet/:id/connections*`, `/fleet/:id/name`): the
//! connections an operator keeps to a machine and the name they give it.
//!
//! Split from `http.rs` as one contiguous section. The router in `http.rs` still owns the path
//! registration; this module owns the handler bodies and the shapes on their wire. Its reach into
//! the parent is the shared seams every operator route uses: `AppState`, the `OperatorSession`
//! gate and the channel/audit vocabulary.

use super::fleet_views::{
    channel_activity_view, day_view, last_outages_with_claims, outage_view, DeviceView, RetryView,
};
use super::*;

/// `POST /fleet/:id/name`: the operator's label for a machine, or `null` to clear it.
#[derive(Deserialize)]
pub(super) struct RenameDevice {
    name: Option<String>,
}

/// `GET /fleet/:id/connections`: this device's saved terminal presets.
pub(super) async fn list_connections(
    State(app): State<AppState>,
    Path(device_id): Path<String>,
    _: OperatorSession,
) -> Result<Json<Vec<connections::Connection>>, ApiError> {
    app.device_for(&app.principal(), &device_id, WS_DEVICE_DENIED)?;
    Ok(Json(lock(&app.connections).list(&device_id)))
}

/// `POST /fleet/:id/connections`: save one preset.
pub(super) async fn save_connection(
    State(app): State<AppState>,
    Path(device_id): Path<String>,
    _: OperatorSession,
    Json(draft): Json<connections::Draft>,
) -> Result<(StatusCode, Json<connections::Connection>), ApiError> {
    app.device_for(&app.principal(), &device_id, WS_DEVICE_DENIED)?;
    let saved = lock(&app.connections)
        .add(&device_id, draft)
        .map_err(ApiError::bad_request)?;
    Ok((StatusCode::CREATED, Json(saved)))
}

/// `DELETE /fleet/:id/connections/:connection`: forget one preset.
pub(super) async fn remove_connection(
    State(app): State<AppState>,
    Path((device_id, connection_id)): Path<(String, String)>,
    _: OperatorSession,
) -> Result<StatusCode, ApiError> {
    app.device_for(&app.principal(), &device_id, WS_DEVICE_DENIED)?;
    let removed = lock(&app.connections)
        .remove(&device_id, &connection_id)
        .map_err(ApiError::bad_request)?;
    if removed {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found("no_such_connection"))
    }
}

pub(super) async fn rename_device(
    State(app): State<AppState>,
    Path(device_id): Path<String>,
    session: OperatorSession,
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

    let renamed = {
        let mut devices = lock(&app.devices);
        devices
            .rename_for(&device_id, name, &app.principal().workspace)
            .map_err(|error| match error {
                RegisterError::WorkspaceDenied(code) => ApiError::forbidden(code),
                _ => ApiError::bad_request("registry_unwritable"),
            })?
    };
    let Some(device) = renamed else {
        return Err(ApiError::not_found("no_such_device"));
    };

    // Not a device action: the label lives in this console's registry, so it is not written to the
    // device audit. `session` is what proves the caller is the operator.
    let _ = session;

    // The rename answers with the row the page replaces, so it carries the same day the list
    // serves: the local calendar day, the same rule, and a machine with no line today still gets no
    // `today`.
    let window = app.audit.fleet_window().await;
    let last_outages = last_outages_with_claims(&window.boundaries.last_outages, &app);
    let day = app.audit.day((app.now)()).await;
    // The same one presence read the fleet list serves: this row is the list's row, not a second
    // derivation of the channel map.
    let presence = app
        .channels
        .presence_view(&app.principal().workspace)
        .with_last_lefts(&window.boundaries.last_lefts);
    let row = presence.row(&device.id);
    let epoch = app.channels.applied_epoch(&device.id);
    let epoch_confirmed_at_ms = row.and_then(|row| row.epoch_confirmed_at_ms);
    // A fact is owed until the device reports applying the epoch or a newer one: the ledger
    // clears it on `pending.epoch <= reported`, so a reported epoch above the workspace's owes
    // nothing either.
    let control_pending = app.channels.supports_control(&device.id)
        && epoch.is_none_or(|applied| applied < app.workspace().grant_epoch);
    Ok(Json(DeviceView {
        online: row.is_some_and(|row| row.online),
        services: row
            .map(|row| {
                row.services
                    .iter()
                    .map(|name| name.as_str().to_owned())
                    .collect()
            })
            .unwrap_or_default(),
        version: app.channels.version(&device.id),
        host: app.channels.host(&device.id),
        update: app.channels.update(&device.id),
        name: device.name.or_else(|| app.channels.name(&device.id)),
        last_attempt: app.channels.retry(&device.id).map(|note| RetryView {
            attempts: note.attempts,
            reason: note.reason,
        }),
        today: day_view(day.devices.get(&device.id), day.since_ms, day.bounded),
        last_outage: outage_view(last_outages.get(&device.id).copied()),
        last_left_ms: row
            .and_then(|row| row.last_left_ms)
            .or_else(|| window.boundaries.last_lefts.get(&device.id).copied()),
        channel_activity: channel_activity_view(
            window.boundaries.activity.get(&device.id).copied(),
            window.read,
        ),
        last_frame_ms: row.and_then(|row| row.last_frame_ms),
        epoch,
        epoch_confirmed_at_ms,
        control_pending,
        id: device.id,
        public_key: device.public_key,
        registered_at_ms: device.registered_at_ms,
        last_seen_ms: device.last_seen_ms,
    }))
}

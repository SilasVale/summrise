//! The fleet device administration routes (`/fleet/:id/connections*`, `/fleet/:id/name`): the
//! connections an operator keeps to a machine and the name they give it.
//!
//! Split from `http.rs` as one contiguous section. The router in `http.rs` still owns the path
//! registration; this module owns the handler bodies and the shapes on their wire. Its reach into
//! the parent is the shared seams every operator route uses: `AppState`, the `OperatorSession`
//! gate and the channel/audit vocabulary.

use super::c4::DeviceEpochView;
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

    // The page holds this row: the registry changed, so publish the invalidation now.
    app.audit.publish_fleet_changed();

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
    let c4 = DeviceEpochView::read(&app, &device.id, row, app.workspace().grant_epoch);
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
        c4,
        id: device.id,
        public_key: device.public_key,
        registered_at_ms: device.registered_at_ms,
        last_seen_ms: device.last_seen_ms,
    }))
}

/// `DELETE /devices/:id`: revoke a machine. The operator's answer to a stolen or retired box.
pub(super) async fn remove_device(
    State(app): State<AppState>,
    Path(device_id): Path<String>,
    _: OperatorSession,
) -> Result<StatusCode, ApiError> {
    let removed = {
        let mut devices = lock(&app.devices);
        devices
            .remove_for(&device_id, &app.principal().workspace)
            .map_err(|error| match error {
                RegisterError::WorkspaceDenied(code) => ApiError::forbidden(code),
                _ => ApiError::bad_request("registry_unwritable"),
            })?
    };
    if !removed {
        return Err(ApiError::not_found("no_such_device"));
    }
    // The row is gone from the registry: the page's fleet is stale from here on.
    app.audit.publish_fleet_changed();
    // The device's permanent tokens are scoped to it; a removed machine leaves no token that only a
    // hand-edit could clear. A failed write is logged rather than failing the removal: the tokens can
    // no longer reach a registered device either way.
    let revoked = lock(&app.tokens).revoke_for_device_for(&device_id, &app.principal().workspace);
    match revoked {
        Ok(revoked) => {
            for _ in revoked {
                app.record(
                    "token_revoke",
                    Some(&device_id),
                    StatusCode::NO_CONTENT,
                    Some("device_removed"),
                )
                .await;
            }
        }
        Err(_) => eprintln!(
            "summrise-console: the tokens of removed device {device_id} could not be revoked"
        ),
    }
    // The removed machine's tokens are revoked (or could not be read): either way the names the
    // page holds may have changed.
    app.audit.publish_tokens_changed();

    // A removal is a revocation event: the workspace's grant epoch moves, so every token and
    // signed grant minted before it is stale even inside its own expiry. The device is already
    // removed and its tokens revoked, so a bump that cannot be persisted is logged, not returned.
    let principal = app.principal();
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    let workspace_id = workspace.id.to_string();
    // The epoch the configured subkey's certificate names. It was minted against the epoch that is
    // current *now*: the bump below invalidates tokens issued before it, it does not re-issue the
    // certificate, and startup refuses a certificate whose epoch differs from the workspace's. The
    // mint-side binding (C5b M1 Step 5, D1) therefore takes the pre-bump value.
    let pre_bump_epoch = workspace.grant_epoch;
    match workspace
        .bump_grant_epoch(&principal, &app.data, (app.now)(), &app.audit)
        .await
    {
        Ok(epoch) => {
            *lock(&app.workspace) = workspace;
            // The one bump path: a live device learns the epoch now, and an unacknowledged fact
            // is retried instead of waiting for the device's next reconnect.
            broadcast_epoch(&app, &workspace_id, epoch);
        }
        Err(error) => eprintln!(
            "summrise-console: the grant epoch was not bumped after removing {device_id}: {error:?}"
        ),
    }

    // A removal also revokes the machine's mesh peer id, in the snapshot's own epoch. The device
    // id and the mesh peer id are one key only under the node identity check (P2-2), so without
    // `SUMMRISE_NODE=1` the console cannot know the peer key and appends nothing rather than
    // revoking the wrong id. A live device learns the snapshot now; a reconnect is owed it.
    let workspace_id = app.workspace_id();
    if node_mode_enabled() && is_canonical_peer_id(&device_id) {
        // The mint-side subkey binding (C5b M1 Step 5, D1): the snapshot itself carries no grant
        // epoch, so `grant_key` stays the chain anchor argument and the root signs only when no
        // subkey is configured. `signed_epoch` is the certificate's own epoch (see above).
        let grant_epoch = pre_bump_epoch;
        match app.revocations().revoke(
            &device_id,
            (app.now)(),
            &app.grant_key,
            &workspace_id.to_string(),
            app.subkey.as_ref(),
            grant_epoch,
        ) {
            Ok(Some(epoch)) => {
                if let Some(frame) = app.revocations().frame() {
                    app.channels
                        .broadcast_revocation(&workspace_id, epoch, frame);
                }
            }
            Ok(None) => {}
            Err(error) => eprintln!(
                "summrise-console: the peer revocation was not recorded for {device_id}: {error}"
            ),
        }
    } else if !node_mode_enabled() {
        eprintln!(
            "summrise-console: not revoking {device_id}'s peer id: SUMMRISE_NODE is not 1, so the \
             device id and the mesh peer id are not known to be one key"
        );
    }

    // The registration is gone, so the device's next connect is refused; closing the live channel
    // makes the revocation immediate instead of waiting for a disconnect.
    app.channels.disconnect(&device_id);
    Ok(StatusCode::NO_CONTENT)
}

/// Whether this deployment runs the node identity check (`SUMMRISE_NODE=1`), the rule that makes
/// the console's device id and the mesh peer id one key (P2-2).
fn node_mode_enabled() -> bool {
    std::env::var_os("SUMMRISE_NODE").is_some_and(|value| value == "1")
}

/// Whether a value is a canonical mesh peer id: 64 lowercase hex characters.
fn is_canonical_peer_id(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::workspace_test_support::*;

    /// A registration adds a row to the fleet the page holds, so it is published at the write.
    #[tokio::test]
    async fn a_registration_publishes_a_fleet_event() {
        let fixture = Fixture::new("fleet-register-event");
        let mut live = fixture.console.inner.audit.follow();

        let _ = fixture.register(&signing_key(0xa1)).await;

        assert_eq!(
            next_named(&mut live, "fleet"),
            serde_json::json!({ "fleet": true })
        );
    }

    /// A rename changes a row the page already holds: the same invalidation, no fallback wait.
    #[tokio::test]
    async fn a_rename_publishes_a_fleet_event() {
        let fixture = Fixture::new("fleet-rename-event");
        let session = fixture.authenticate().await;
        let (device_id, _channel) = fixture.register(&signing_key(0xa1)).await;
        let mut live = fixture.console.inner.audit.follow();

        let (status, body) = send(
            fixture.app(),
            post_json_bearer(
                &format!("/fleet/{device_id}/name"),
                &session,
                serde_json::json!({ "name": "the renamed machine" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            next_named(&mut live, "fleet"),
            serde_json::json!({ "fleet": true })
        );
    }

    /// A removal drops the row and revokes its tokens: two lists change, each gets its event.
    #[tokio::test]
    async fn a_removal_publishes_the_fleet_and_the_token_invalidations() {
        let fixture = Fixture::new("fleet-remove-event");
        let session = fixture.authenticate().await;
        let (device_id, _channel) = fixture.register(&signing_key(0xa1)).await;
        let _ = fixture.create_device_token(&session, &device_id).await;
        let mut live = fixture.console.inner.audit.follow();

        let (status, _) = send(
            fixture.app(),
            delete_bearer(&format!("/fleet/{device_id}"), &session),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            next_named(&mut live, "fleet"),
            serde_json::json!({ "fleet": true })
        );
        assert_eq!(
            next_named(&mut live, "token"),
            serde_json::json!({ "token": true })
        );
    }
}

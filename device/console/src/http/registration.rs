//! The device channel route (`GET /devices/:id/channel`): the one live socket a registered
//! machine holds.
//!
//! Split from `http.rs` as one contiguous section. The router in `http.rs` still owns the path
//! registration; this module owns the handler body and the shapes on its wire. Device registration
//! (`POST /devices`), its one-time-code enrollment and its request/answer DTOs moved to
//! `summrise-control` (C3b of C5b M3b); the channel handler stays console-owned until C5d deletes
//! it with the channels. Its reach into the parent is the shared seams the handler uses:
//! `AppState`, the channel/audit vocabulary and the C4 control-fact signer.

use super::c4::signed_control_frame;
use super::*;

/// `GET /devices/{id}/channel`: the device dials in, and this socket becomes its one live channel.
///
/// Authentication is the token registration returned. An unregistered id and a wrong token are the
/// same 401 on purpose: the route does not confirm which devices exist to someone without a token.
/// A second channel for the same device replaces this one; `channels` owns that rule.
pub(super) async fn device_channel(
    State(app): State<AppState>,
    Path(device_id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !app.device_authorized(&device_id, &headers) {
        let audited = audit_device_id(&device_id);
        return app
            .refuse_as(
                audited.as_deref(),
                ApiError::unauthorized(),
                "bad_device_token",
            )
            .await
            .into_response();
    }

    // Record the verified owner at connect, from the registry row only — never from the URL or a
    // query parameter. Both the stream registry and the journal replay gate use this one fact; a
    // later cursor or subscribe from another workspace is then refused before any bytes are moved.
    let owner = lock(&app.devices)
        .get_for(&device_id, &app.principal().workspace)
        .map(|device| device.owner);
    if let Some(owner) = owner {
        app.channels.admit_for(&device_id, &owner);
        app.audit.admit_for(&device_id, &owner);
    }

    lock(&app.devices).touch(&device_id, (app.now)());

    // `?v=` is the device volunteering its version, so the operator's device list can name it
    // without asking the device for a grant first. Bounded and character-checked: it is displayed.
    if let Some(version) = params.get("v") {
        let plausible = !version.is_empty()
            && version.len() <= 32
            && version
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'));
        if plausible {
            app.channels.announce_version(&device_id, version);
            // The channel is live memory; the registry is what survives a restart, and an offline
            // device is read from the registry.
            let _ = lock(&app.devices).record_version(&device_id, version);
        }
    }
    // How the attempt before this one ended. A device cannot report a failure over the connection that
    // failed, so it tells the console on the next success — the note is one attempt behind by nature.
    let attempts = params
        .get("a")
        .and_then(|value| value.parse::<u8>().ok())
        .unwrap_or(0);
    let reason = params
        .get("e")
        .filter(|value| value.len() <= 200 && !value.chars().any(|c| c.is_control()))
        .cloned()
        .unwrap_or_default();
    if attempts > 0 || !reason.is_empty() {
        app.channels
            .announce_retry(&device_id, crate::channels::RetryNote { attempts, reason });
    }

    if let Some(name) = params.get("n") {
        let plausible =
            !name.is_empty() && name.len() <= 64 && !name.chars().any(|c| c.is_control());
        if plausible {
            app.channels.announce_name(&device_id, name);
            // A machine that has never been renamed should be called what it calls itself, not by a
            // digest the operator cannot read. An operator's rename always wins: the announcement
            // only fills a name that is absent.
            let has_name = lock(&app.devices)
                .get_for(&device_id, &app.principal().workspace)
                .map(|device| device.name.is_some())
                .unwrap_or(true);
            if !has_name {
                let _ = lock(&app.devices).rename_for(
                    &device_id,
                    Some(name.to_owned()),
                    &app.principal().workspace,
                );
            }
        }
    }

    // Owe this join the current epoch. It is written as soon as the device's status frame
    // advertises `features.control_state`; an old device never receives the unknown frame.
    let workspace = app.workspace();
    if let Some(frame) =
        signed_control_frame(&app, &workspace.id.to_string(), workspace.grant_epoch)
    {
        app.channels
            .offer_epoch(&device_id, workspace.grant_epoch, frame);
    }
    // Owe this join the current revocation snapshot too. It is written once the device's status
    // frame advertises `features.revocations`; an old device never receives the unknown frame.
    if let Some(frame) = app.revocations().frame() {
        app.channels
            .offer_revocation(&device_id, app.revocations().epoch(), frame);
    }
    c4::start_control_retry(&app);

    upgrade.on_upgrade(move |socket| async move {
        app.channels.serve(device_id, socket).await;
    })
}

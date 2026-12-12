//! The device-facing routes (`/devices`, `/devices/:id/channel`): a device registers with a
//! one-time code and then holds its channel, plus the control-retry task the channel starts.
//!
//! Split from `http.rs` as one contiguous section. The router in `http.rs` still owns the path
//! registration; this module owns the handler bodies and the shapes on their wire. Its reach into
//! the parent is the shared seams the device routes use: `AppState`, the registration request and
//! response shapes, and the channel/audit vocabulary.

use super::*;
use super::c4::signed_control_frame;

/// `POST /devices`: a device proves possession of a key and a one-time code, then receives the token
/// its channel uses.
///
/// The checks run in this order, and the code is spent only after the signature verifies:
///
/// 1. `public_key` is a valid Ed25519 point and `id` decodes to the same 32 bytes (400);
/// 2. `ts_ms` is within five minutes of the console's clock (403 `stale_timestamp`);
/// 3. the signature verifies over exactly `register\n{id}\n{code}\n{ts_ms}` (403 `bad_signature`);
/// 4. the code exists and has not expired (403 `unknown_code`), and is consumed atomically.
///
/// The id is canonicalised to lowercase hex, but the signed message uses the id exactly as the
/// device presented it, so a device that signs its canonical id always matches.
pub(super) async fn register_device(
    State(app): State<AppState>,
    Json(request): Json<RegisterDevice>,
) -> Result<Json<RegisterResponse>, ApiError> {
    let now = (app.now)();
    let presented_id = audit_device_id(&request.id);

    let verifying = match devices::verifying_key(&request.public_key) {
        Some(verifying) => verifying,
        None => {
            return Err(app
                .refuse(
                    presented_id.as_deref(),
                    ApiError::bad_request("invalid_public_key"),
                )
                .await)
        }
    };
    let key_bytes = verifying.to_bytes();
    if hex::decode_32(&request.id) != Some(key_bytes) {
        return Err(app
            .refuse(
                presented_id.as_deref(),
                ApiError::bad_request("id_mismatch"),
            )
            .await);
    }

    if request.ts_ms.abs_diff(now) > REGISTRATION_SKEW_MS {
        return Err(app
            .refuse(
                presented_id.as_deref(),
                ApiError::forbidden("stale_timestamp"),
            )
            .await);
    }

    let signature =
        match hex::decode_64(&request.signature).map(|bytes| Signature::from_bytes(&bytes)) {
            Some(signature) => signature,
            None => {
                return Err(app
                    .refuse(
                        presented_id.as_deref(),
                        ApiError::bad_request("invalid_signature"),
                    )
                    .await)
            }
        };
    let message = format!(
        "register\n{}\n{}\n{}",
        request.id, request.code, request.ts_ms
    );
    if verifying
        .verify_strict(message.as_bytes(), &signature)
        .is_err()
    {
        return Err(app
            .refuse(
                presented_id.as_deref(),
                ApiError::forbidden("bad_signature"),
            )
            .await);
    }

    // A revoked identity cannot re-register under the same key: re-enrolling a removed device
    // needs a new identity key (the F3 rotation rule), so a peer id in the signed snapshot is
    // refused here, after the key's signature proved the holder and before its code is spent.
    // The caller proved possession of the key above, so naming the refusal costs no oracle.
    if app.revocations().is_revoked(&request.id) {
        return Err(app
            .refuse(presented_id.as_deref(), ApiError::forbidden("revoked_peer"))
            .await);
    }

    // Device enrollment is unauthenticated: the one-time code IS the issuer's proof. Spend it in
    // the verified local workspace only, so a code minted by another workspace stays pending there.
    let consumed = lock(&app.codes).consume_for(&request.code, now, &app.principal().workspace);
    match consumed {
        Ok(()) => {}
        Err(ConsumeError::Unknown) => {
            return Err(app
                .refuse(presented_id.as_deref(), ApiError::forbidden("unknown_code"))
                .await)
        }
        // A code from another workspace is refused by wire code alone: no workspace id enters the
        // answer, the audit or the device, and the code is left pending for its real issuer.
        Err(ConsumeError::WorkspaceDenied(code)) => {
            return Err(app
                .refuse(presented_id.as_deref(), ApiError::forbidden(code))
                .await)
        }
        Err(ConsumeError::Storage) => {
            return Err(app
                .refuse(presented_id.as_deref(), ApiError::internal())
                .await)
        }
    }

    let token = random_32();
    // `register` stamps the registry's load-time workspace, which is the same persisted id the
    // principal carries, and is the only path that stores the channel token hash (Task 3 M3).
    // The ownership decision already happened at the code spend above; no request data names an
    // owner here.
    let registered =
        lock(&app.devices).register(&request.id, &request.public_key, request.name, &token, now);
    let device = match registered {
        Ok(device) => device,
        Err(error) => {
            let refusal = match error {
                RegisterError::InvalidPublicKey => ApiError::bad_request("invalid_public_key"),
                RegisterError::IdMismatch => ApiError::bad_request("id_mismatch"),
                RegisterError::Conflict => ApiError::bad_request("device_conflict"),
                RegisterError::Storage => ApiError::internal(),
                RegisterError::WorkspaceDenied(code) => ApiError::forbidden(code),
            };
            return Err(app.refuse(presented_id.as_deref(), refusal).await);
        }
    };

    app.record("register", Some(&device.id), StatusCode::OK, None)
        .await;

    let enrollment = if control_plane::claims_enabled() {
        let workspace = app.principal().workspace.as_hex();
        let epoch = app.workspace().grant_epoch;
        match control_plane::mint(
            &app.grant_key,
            &workspace,
            &device.id,
            &device.id,
            epoch,
            now,
        ) {
            Ok(envelope) => Some(envelope),
            // The id was proved to be this key above and the workspace id is internally minted;
            // a mint failure can only be a local fault, never a caller-facing reason.
            Err(_) => {
                return Err(app
                    .refuse(presented_id.as_deref(), ApiError::internal())
                    .await)
            }
        }
    } else {
        None
    };

    Ok(Json(RegisterResponse {
        device,
        token: hex::encode(&token),
        enrollment,
        mesh: app.workspace().mesh.as_ref().map(MeshTrust::stored),
    }))
}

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
    start_control_retry(&app);

    upgrade.on_upgrade(move |socket| async move {
        app.channels.serve(device_id, socket).await;
    })
}

/// Start this process's one control-retry task, if it is not running.
///
/// The task is the delivery obligation's clock: it ticks once a second and
/// [`ChannelRegistry::retry_pending_control`] decides per device whether ten seconds have passed.
/// One task per process is enough because the ledger lives in the one registry; the first device
/// join starts it and it lives as long as the process.
fn start_control_retry(app: &AppState) {
    static STARTED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let app = app.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        let mut last_stuck = 0;
        let mut last_revocation_stuck = 0;
        loop {
            tick.tick().await;
            let now = (app.now)();
            app.channels.retry_pending_control(now);
            app.channels.retry_pending_revocations(now);
            // Until the observability slice serves these on /health, the console's own log is
            // where a stuck fact is visible: one line when the count changes, not one a second.
            let stuck = app.channels.control_stuck(now);
            if stuck != last_stuck {
                eprintln!(
                    "summrise-console: control delivery: {} pending, {stuck} stuck past the gate",
                    app.channels.control_pending()
                );
                last_stuck = stuck;
            }
            let revocation_stuck = app.channels.revocation_stuck(now);
            if revocation_stuck != last_revocation_stuck {
                eprintln!(
                    "summrise-console: revocation delivery: {} pending, {revocation_stuck} stuck past the gate",
                    app.channels.revocation_pending()
                );
                last_revocation_stuck = revocation_stuck;
            }
        }
    });
}

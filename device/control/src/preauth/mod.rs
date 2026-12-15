//! The one pre-assertion route: `POST /devices` (device bootstrap).
//!
//! A new machine proves possession of an Ed25519 key and spends a one-time code the operator
//! minted. This is the only control row outside the hub entry's operator-assertion gate: the
//! reverse proxy's TLS + the entry's host gate protect it, and the signed proof + the one-time
//! code are its authority. It does not read a cookie, session or bearer, and it exposes only
//! registration — no channel, no status, no other pre-auth door.
//!
//! Ported from the console's `http/registration.rs`: the check order is unchanged (key/id
//! validity → clock skew → signature → revoked peer → one-time code → registry), the code is
//! spent only after the signature verifies, a revoked identity cannot re-register, and the
//! enrollment credential is **always** minted (M3b removed the staging flag; no root fallback —
//! a subkey that no longer chains is a closed `500 internal`). The answer carries the channel
//! token once, the enrollment envelope, its epoch subkey certificate and the workspace's mesh
//! record when it has one.

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use ed25519_dalek::Signature;

use crate::codes::ConsumeError;
use crate::devices::{verifying_key, RegisterError};
use crate::workspace::MeshTrust;

use super::serve::error::ApiError;
use super::serve::state::ControlState;
use super::serve::wire::{audit_device_id, RegisterDevice, RegisterResponse};
use super::{hex, serve::routes::ControlRoute};

/// How far a device's registration clock may differ from the hub's: five minutes.
pub const REGISTRATION_SKEW_MS: u64 = 5 * 60 * 1000;

/// The pre-auth row: the one route mounted outside the assertion gate.
pub const PREAUTH_ROUTES: &[ControlRoute] = &[ControlRoute {
    id: "devices.register",
    method: "POST",
    path: "/devices",
    auth: super::serve::routes::ControlAuth::Enroll,
}];

/// `POST /devices`: a device proves possession of a key and a one-time code, then receives the
/// token its channel uses and its enrollment credential.
///
/// Checks run in this order, and the code is spent only after the signature verifies:
/// 1. `public_key` is a valid Ed25519 point and `id` decodes to the same 32 bytes (400);
/// 2. `ts_ms` is within five minutes of the hub's clock (403 `stale_timestamp`);
/// 3. the signature verifies over exactly `register\n{id}\n{code}\n{ts_ms}` (403 `bad_signature`);
/// 4. a revoked peer id is refused before the code is spent (403 `revoked_peer`);
/// 5. the code exists, has not expired and belongs to this workspace (403 `unknown_code` / the
///    store's closed code), consumed atomically;
/// 6. the registry records the row (and its channel token hash).
///
/// Refusals are answered closed and are not written to the audit: an unauthenticated caller can
/// rotate nothing, and the hub keeps no denial store. A successful registration writes one
/// `register` row naming the device and publishes the fleet invalidation.
pub async fn register_device(
    State(state): State<ControlState>,
    Json(request): Json<RegisterDevice>,
) -> Result<Json<RegisterResponse>, ApiError> {
    let now = state.now_ms();
    let presented_id = audit_device_id(&request.id);

    let verifying = match verifying_key(&request.public_key) {
        Some(verifying) => verifying,
        None => {
            return Err(ApiError::bad_request("invalid_public_key"));
        }
    };
    let key_bytes = verifying.to_bytes();
    if hex::decode_32(&request.id) != Some(key_bytes) {
        return Err(ApiError::bad_request("id_mismatch"));
    }

    if request.ts_ms.abs_diff(now) > REGISTRATION_SKEW_MS {
        return Err(ApiError::forbidden("stale_timestamp"));
    }

    let signature =
        match hex::decode_64(&request.signature).map(|bytes| Signature::from_bytes(&bytes)) {
            Some(signature) => signature,
            None => return Err(ApiError::bad_request("invalid_signature")),
        };
    let message = format!(
        "register\n{}\n{}\n{}",
        request.id, request.code, request.ts_ms
    );
    if verifying
        .verify_strict(message.as_bytes(), &signature)
        .is_err()
    {
        return Err(ApiError::forbidden("bad_signature"));
    }

    // A revoked identity cannot re-register under the same key: re-enrolling a removed device
    // needs a new identity key, so a peer id in the signed snapshot is refused here, after the
    // key's signature proved the holder and before its code is spent.
    if state.role().revocations.is_revoked(&request.id) {
        return Err(ApiError::forbidden("revoked_peer"));
    }

    // Device enrollment is unauthenticated: the one-time code IS the issuer's proof. Spend it in
    // the verified hosted workspace only, so a code minted by another workspace stays pending.
    let consumed = {
        let workspace = state.workspace_id();
        state
            .role()
            .codes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .consume_for(&request.code, now, &workspace)
    };
    match consumed {
        Ok(()) => {}
        Err(ConsumeError::Unknown) => return Err(ApiError::forbidden("unknown_code")),
        // A code from another workspace is refused by wire code alone: no workspace id enters
        // the answer, and the code is left pending for its real issuer.
        Err(ConsumeError::WorkspaceDenied(code)) => return Err(ApiError::forbidden(code)),
        Err(ConsumeError::Storage) => return Err(ApiError::internal()),
    }

    let token = crate::auth::random_32();
    // `register` stamps the registry's load-time workspace (the same persisted id the hosted
    // workspace carries) and is the only path that stores the channel token hash.
    let device = {
        let mut devices = state
            .role()
            .devices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        devices.register(&request.id, &request.public_key, request.name, &token, now)
    };
    let device = match device {
        Ok(device) => device,
        Err(error) => {
            let refusal = match error {
                RegisterError::InvalidPublicKey => ApiError::bad_request("invalid_public_key"),
                RegisterError::IdMismatch => ApiError::bad_request("id_mismatch"),
                RegisterError::Conflict => ApiError::bad_request("device_conflict"),
                RegisterError::Storage => ApiError::internal(),
                RegisterError::WorkspaceDenied(code) => ApiError::forbidden(code),
            };
            return Err(refusal);
        }
    };

    state
        .record("register", Some(&device.id), StatusCode::OK, None)
        .await;
    // A registered machine is a new row in the fleet the page holds.
    state.audit().fleet_changed();

    // The enrollment credential is always minted: there is no staging flag and no root fallback.
    // A mint failure (including a configured subkey that no longer chains) can only be a local
    // fault, never a caller-facing reason.
    let minted = state
        .role()
        .mint_enrollment(&device.id, &device.id, now)
        .map_err(|_| ApiError::internal())?;
    let mesh = state.workspace().mesh.as_ref().map(MeshTrust::stored);

    let _ = presented_id;
    Ok(Json(RegisterResponse {
        device,
        token: hex::encode(&token),
        enrollment: Some(minted.envelope),
        subkey: minted.subkey,
        mesh,
    }))
}

/// The pre-auth router: `POST /devices` only, mounted outside the hub entry's assertion gate.
pub fn router(state: ControlState) -> axum::Router {
    use axum::routing::post;
    axum::Router::new()
        .route("/devices", post(register_device))
        .with_state(state)
}

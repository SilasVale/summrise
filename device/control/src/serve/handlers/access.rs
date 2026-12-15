//! The access credential routes (`/grants`, `/tokens*`): what an operator or an AI client may
//! carry to the devices.
//!
//! Ported from the console's `http/access.rs`: the grant is signed by the control role's
//! subkey-only wrapper (an epoch-bearing grant; a subkey that no longer chains refuses closed
//! and never falls back to a root signature), and the token store is the control role's own.
//! The caller is the entry-verified principal; `POST /grants` asks the operator rung, the
//! token writes the admin rung. The `OperatorSession`/bearer machinery, the device channel and
//! the live tool read are gone: a plugin tool is checked against the presence seam's advertised
//! list (the same device fact, with no channel here).

use std::collections::BTreeSet;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde_json::Value;

use crate::tokens::{TokenError, TokenScope};

use super::super::error::ApiError;
use super::super::state::{ControlCaller, ControlState};
use super::super::wire::{audit_device_id, CreateGrant, CreateToken, CreatedToken};
use super::{consent_detail, deny, record};

/// `POST /grants`: the operator asks the hub to sign what a request may do on one device.
pub async fn create_grant(
    State(state): State<ControlState>,
    caller: ControlCaller,
    Json(request): Json<CreateGrant>,
) -> Result<Json<Value>, ApiError> {
    caller.require_operator(&state).await?;
    let device_id = audit_device_id(&request.device_id);
    if let Err(error) = state.device_for(
        &caller.principal(),
        &request.device_id,
        "workspace_device_denied",
    ) {
        return Err(deny(&state, device_id.as_deref(), error).await);
    }

    // Every control-role grant is epoch-bearing and subkey-signed: there is no channel to ask
    // whether a device advertised the pin, and no root seed to fall back to. The device that
    // verifies the grant chain-checks the subkey certificate carried beside the envelope.
    let signed = state.role().mint_grant(
        &request.device_id,
        request.tools,
        request.expires_in_s,
        request.allow_destructive,
        state.now_ms(),
    );
    let signed = match signed {
        Ok(signed) => signed,
        Err(error) => {
            let refusal = match error {
                crate::grants::GrantError::EmptyTools => ApiError::bad_request("empty_tools"),
                crate::grants::GrantError::UnknownTool => ApiError::bad_request("unknown_tool"),
                crate::grants::GrantError::ExpiryTooShort => {
                    ApiError::bad_request("expiry_too_short")
                }
                crate::grants::GrantError::ExpiryTooLong => {
                    ApiError::bad_request("expiry_too_long")
                }
                crate::grants::GrantError::EpochLifetimeTooLong => {
                    ApiError::bad_request("epoch_lifetime_too_long")
                }
                // A configured subkey that no longer chains (expired, or the workspace epoch
                // moved past its certificate) is a deployment fault, not this request's: the
                // same internal refusal a storage failure answers with, naming no key facts.
                crate::grants::GrantError::SubkeyInvalid => ApiError::internal(),
            };
            return Err(deny(&state, device_id.as_deref(), refusal).await);
        }
    };

    record(
        &state,
        "grant",
        Some(signed.grant.device_id.as_str()),
        StatusCode::OK,
        Some(consent_detail(signed.grant.allow_destructive)),
    )
    .await;

    // The envelope, with the subkey certificate as a sibling member when a subkey signed: one
    // document, understood by old readers (which ignore the extra member) and by the device
    // door that chain-checks it. No certificate configured is the unchanged envelope alone.
    let envelope = crate::grants::GrantEnvelope {
        grant: signed.grant,
        signature: crate::hex::encode(&signed.signature.to_bytes()),
    };
    let mut body = serde_json::to_value(envelope).map_err(|_| ApiError::internal())?;
    if let Some(subkey) = signed.subkey {
        body["subkey"] = subkey.to_value();
    }
    Ok(Json(body))
}

/// `GET /tokens`: the workspace's tokens, newest first, without hashes or secrets.
pub async fn list_tokens(
    State(state): State<ControlState>,
    caller: ControlCaller,
) -> Json<Vec<crate::tokens::TokenMeta>> {
    let principal = caller.principal();
    Json(
        state
            .role()
            .tokens
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .list_for(&principal.workspace),
    )
}

/// `POST /tokens`: mint one token for one device or an explicit device list.
///
/// The answer is the only time the plaintext exists outside the operator's client: the store
/// keeps its SHA-256, the list reports metadata only, and the audit line names the device and
/// never the token.
pub async fn create_token(
    State(state): State<ControlState>,
    caller: ControlCaller,
    Json(request): Json<CreateToken>,
) -> Result<(StatusCode, Json<CreatedToken>), ApiError> {
    caller.require_admin(&state).await?;
    let principal = caller.principal();
    // The failure audit names the requested device when the request named one; an aggregate
    // token names none, so its refusal is a scope fact, not a device fact.
    let audit_id = request.device_id.as_deref().and_then(audit_device_id);
    let scope = match (request.device_id.clone(), request.device_ids.clone()) {
        (Some(device_id), None) => TokenScope::Device(device_id),
        (None, Some(device_ids)) => TokenScope::Devices(device_ids),
        (Some(_), Some(_)) => {
            return Err(deny(
                &state,
                audit_id.as_deref(),
                ApiError::bad_request("ambiguous_scope"),
            )
            .await)
        }
        (None, None) => {
            return Err(deny(
                &state,
                audit_id.as_deref(),
                ApiError::bad_request("device_required"),
            )
            .await)
        }
    };
    // Resolve the registry before taking the token lock: the closure must not hold a second lock.
    // Only devices owned by the verified principal may be named in a minted token.
    let known: BTreeSet<String> = state
        .role()
        .devices
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .list_for(&principal.workspace)
        .into_iter()
        .map(|device| device.id)
        .collect();

    // The static registry is accepted offline, exactly as before. A name outside it is a plugin
    // tool, and a plugin tool is a device fact: only the device that advertises it can vouch for
    // it. The presence seam is that device fact at the hub; with no source the device is not
    // connected and the same offline refusal the console gave answers.
    let plugin_tools: Vec<String> = request
        .tools
        .iter()
        .filter(|tool| summrise_core::registry::tool(tool).is_none())
        .cloned()
        .collect();
    let mut advertised_tools = BTreeSet::new();
    if let Some(tool) = plugin_tools.first() {
        match &scope {
            // An aggregate token's scope is one list applied to every device, and v1 keeps it on
            // the static registry. A plugin tool is per-device, so this refusal says so.
            TokenScope::Devices(_) => {
                let refusal = ApiError::bad_request("unknown_tool").saying(format!(
                    "plugin tools are per-device in v1; mint a token for the device that advertises \
                     {tool}"
                ));
                return Err(deny(&state, audit_id.as_deref(), refusal).await);
            }
            TokenScope::Device(device_id) => {
                if !known.contains(device_id) {
                    return Err(deny(
                        &state,
                        audit_id.as_deref(),
                        ApiError::not_found("unknown_device"),
                    )
                    .await);
                }
                let facts = state.presence().facts(&principal.workspace, device_id);
                if !facts.online {
                    let refusal = ApiError::bad_request("unknown_tool").saying(format!(
                        "the machine is not connected, so the console cannot check {tool}; \
                         connect the machine, then mint the token"
                    ));
                    return Err(deny(&state, audit_id.as_deref(), refusal).await);
                }
                let advertised: BTreeSet<&str> =
                    facts.advertised_tools.iter().map(String::as_str).collect();
                for tool in &plugin_tools {
                    if !advertised.contains(tool.as_str()) {
                        let refusal = ApiError::bad_request("unknown_tool").saying(format!(
                            "the device does not advertise {tool}; connect it and try again"
                        ));
                        return Err(deny(&state, audit_id.as_deref(), refusal).await);
                    }
                    advertised_tools.insert(tool.clone());
                }
            }
        }
    }

    // Read the epoch before taking the token lock: one lock at a time, as every mutation does.
    let grant_epoch = state.workspace().grant_epoch;
    let now = state.now_ms();
    let created = state
        .role()
        .tokens
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .create_for(
            crate::tokens::Draft {
                name: request.name,
                scope,
                tools: request.tools,
                advertised_tools,
                allow_destructive: request.allow_destructive,
                expires_in_s: request.expires_in_s,
                // The record remembers the epoch it was minted under, so a later revocation can
                // refuse it even before its own expiry.
                grant_epoch: Some(grant_epoch),
                // The claim is the minter's verified role, never a request field: a token cannot
                // claim a role the principal that minted it does not hold.
                role: Some(principal.role),
            },
            |id| known.contains(id),
            now,
            &principal.workspace,
        );

    let (meta, token) = match created {
        Ok(created) => created,
        Err(error) => {
            let refusal = match error {
                TokenError::NameEmpty => ApiError::bad_request("name_empty"),
                TokenError::NameTooLong => ApiError::bad_request("invalid_name"),
                TokenError::EmptyTools => ApiError::bad_request("empty_tools"),
                TokenError::UnknownTool => ApiError::bad_request("unknown_tool").saying(
                    "that tool is not in this build's registry; pick a tool the device advertises",
                ),
                TokenError::UnknownDevice => ApiError::not_found("unknown_device"),
                TokenError::WorkspaceDenied(code) => ApiError::forbidden(code),
                TokenError::EmptyDevices => ApiError::bad_request("empty_devices"),
                TokenError::DuplicateDevice => ApiError::bad_request("duplicate_device"),
                TokenError::TooManyTokens => ApiError::too_many("too_many_tokens"),
                TokenError::ExpiryTooShort => ApiError::bad_request("expiry_too_short"),
                TokenError::ExpiryTooLong => ApiError::bad_request("expiry_too_long"),
                TokenError::Storage => ApiError::internal(),
            };
            return Err(deny(&state, audit_id.as_deref(), refusal).await);
        }
    };

    // The consent is an authorization fact, as it is on a grant: a later review must find it.
    let created_device = (!meta.device_id.is_empty()).then_some(meta.device_id.as_str());
    record(
        &state,
        "token",
        created_device,
        StatusCode::CREATED,
        Some(consent_detail(meta.allow_destructive)),
    )
    .await;
    // The token list the page holds changed with this write.
    state.audit().tokens_changed();

    Ok((StatusCode::CREATED, Json(CreatedToken { meta, token })))
}

/// `POST /tokens/:id/rotate`: replace one token's secret in one write, keeping its scope.
///
/// The answer is the create shape: the new record's public facts and the one and only copy of
/// the new secret. The audit tells the replacement as two facts of the same action — a creation
/// with the replacement's consent and a revocation of the old record (`rotated`) — both naming
/// the device.
pub async fn rotate_token(
    State(state): State<ControlState>,
    Path(id): Path<String>,
    caller: ControlCaller,
) -> Result<(StatusCode, Json<CreatedToken>), ApiError> {
    caller.require_admin(&state).await?;
    let principal = caller.principal();
    let now = state.now_ms();
    let rotated = state
        .role()
        .tokens
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .rotate_for(&id, now, &principal.workspace)
        .map_err(|error| match error {
            TokenError::WorkspaceDenied(code) => ApiError::forbidden(code),
            _ => ApiError::internal(),
        })?;
    let Some((meta, token)) = rotated else {
        return Err(ApiError::not_found("no_such_token"));
    };

    // The consent is an authorization fact, as it is on a creation: a later review must find it.
    record(
        &state,
        "token",
        Some(&meta.device_id),
        StatusCode::CREATED,
        Some(consent_detail(meta.allow_destructive)),
    )
    .await;
    // The old record is gone from the file before this response is built: the same device's
    // revocation is the withdrawal half of the replacement, not a second operator action.
    record(
        &state,
        "token_revoke",
        Some(&meta.device_id),
        StatusCode::CREATED,
        Some("rotated"),
    )
    .await;
    // One invalidation for the replacement: the page rereads the whole list either way.
    state.audit().tokens_changed();

    Ok((StatusCode::CREATED, Json(CreatedToken { meta, token })))
}

/// `DELETE /tokens/:id`: revoke one token. The record is removed, so its next request is 401.
pub async fn revoke_token(
    State(state): State<ControlState>,
    Path(id): Path<String>,
    caller: ControlCaller,
) -> Result<StatusCode, ApiError> {
    caller.require_admin(&state).await?;
    let principal = caller.principal();
    let removed = state
        .role()
        .tokens
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .revoke_for_owner(&id, &principal.workspace)
        .map_err(|error| match error {
            TokenError::WorkspaceDenied(code) => ApiError::forbidden(code),
            _ => ApiError::internal(),
        })?;
    let Some(token) = removed else {
        return Err(ApiError::not_found("no_such_token"));
    };
    record(
        &state,
        "token_revoke",
        Some(&token.device_id),
        StatusCode::NO_CONTENT,
        None,
    )
    .await;
    state.audit().tokens_changed();
    Ok(StatusCode::NO_CONTENT)
}

//! The access credential routes (`/grants`, `/tokens*`): what an operator or an AI client may
//! carry to the devices.
//!
//! Split from `http.rs` as the contiguous grants-and-tokens section: the request shapes, the
//! signed grant, and the permanent tokens that are listed, minted, rotated and revoked. The router
//! in `http.rs` still owns the path registration; this module owns the handler bodies and the
//! shapes on their wire. Its reach into the parent is the shared seams every operator route uses:
//! `AppState`, the `OperatorSession` gate and the channel/audit vocabulary.

use super::tools::{read_live_tools, LiveToolsError};
use super::*;

#[derive(Deserialize)]
pub(super) struct CreateGrant {
    device_id: String,
    tools: Vec<String>,
    expires_in_s: u64,
    /// The operator's explicit consent to destructive tools. Absent means `false`: consent is a
    /// deliberate `true`, never a default.
    #[serde(default)]
    allow_destructive: bool,
}

/// `POST /grants`: the operator asks the console to sign what a request may do on one device.
pub(super) async fn create_grant(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<CreateGrant>,
) -> Result<Json<Value>, ApiError> {
    workspace::require_operator(&app, &session.principal).await?;
    let device_id = audit_device_id(&request.device_id);
    if let Err(error) = app.device_for(&app.principal(), &request.device_id, WS_DEVICE_DENIED) {
        return Err(app.deny(device_id.as_deref(), error).await);
    }

    // A device that never advertised the epoch pin in its status frame verifies only the legacy
    // five-line message; the compatibility branch keeps that grant readable. A device that did
    // advertise the pin keeps the workspace epoch. Both paths keep one consent and one audit row.
    // With an epoch subkey configured, an epoch-bearing grant is signed by the subkey (its
    // certificate rides beside the envelope below); the root remains the chain anchor this
    // call names, and a legacy epoch-0 grant stays root-signed inside the mint.
    let signed = grants::sign_for_device_configured(
        &app.grant_key,
        app.subkey.as_ref(),
        &request.device_id,
        request.tools,
        request.expires_in_s,
        request.allow_destructive,
        (app.now)(),
        app.channels
            .supports_control(&request.device_id)
            .then_some(app.workspace().grant_epoch),
    );
    let signed = match signed {
        Ok(signed) => signed,
        Err(error) => {
            let refusal = match error {
                GrantError::EmptyTools => ApiError::bad_request("empty_tools"),
                GrantError::UnknownTool => ApiError::bad_request("unknown_tool"),
                GrantError::ExpiryTooShort => ApiError::bad_request("expiry_too_short"),
                GrantError::ExpiryTooLong => ApiError::bad_request("expiry_too_long"),
                GrantError::EpochLifetimeTooLong => {
                    ApiError::bad_request("epoch_lifetime_too_long")
                }
                // A configured subkey that no longer chains (expired, or the workspace epoch
                // moved past its certificate) is a deployment fault, not this request's: the
                // same internal refusal a storage failure answers with, naming no key facts.
                GrantError::SubkeyInvalid => ApiError::internal(),
            };
            return Err(app.deny(device_id.as_deref(), refusal).await);
        }
    };

    app.record(
        "grant",
        Some(signed.grant.device_id.as_str()),
        StatusCode::OK,
        Some(consent_detail(signed.grant.allow_destructive)),
    )
    .await;

    // The envelope, with the subkey certificate as a sibling member when a subkey signed: one
    // document, understood by old readers (which ignore the extra member) and by the device
    // door that chain-checks it. No certificate configured is the unchanged envelope alone.
    let mut body = serde_json::to_value(GrantEnvelope {
        grant: signed.grant,
        signature: hex::encode(&signed.signature.to_bytes()),
    })
    .expect("a grant envelope is a wire shape");
    if let Some(certificate) = &signed.subkey {
        body["subkey"] = certificate.to_value();
    }
    Ok(Json(body))
}

#[derive(Deserialize)]
pub(super) struct CreateToken {
    name: String,
    /// One device, for the per-device endpoint. Exactly one of this and `device_ids` is required.
    #[serde(default)]
    device_id: Option<String>,
    /// Several devices, for the aggregate endpoint. Exactly one of this and `device_id` is required.
    #[serde(default)]
    device_ids: Option<Vec<String>>,
    tools: Vec<String>,
    /// The operator's explicit consent to destructive tools under this token. Absent means `false`:
    /// consent is a deliberate `true`, never a default.
    #[serde(default)]
    allow_destructive: bool,
    /// The optional lifetime in seconds. Absent (or `null`) means the token never expires, which is
    /// the default and stays so.
    #[serde(default)]
    expires_in_s: Option<u64>,
}

/// The create answer: the public facts, plus the one and only copy of the secret a client gets.
#[derive(Serialize)]
pub(super) struct CreatedToken {
    #[serde(flatten)]
    meta: TokenMeta,
    /// The plaintext token. Shown once; the console stores only its SHA-256.
    token: String,
}

/// `GET /tokens`: the operator's tokens, newest first, without hashes or secrets.
pub(super) async fn list_tokens(
    State(app): State<AppState>,
    _: OperatorSession,
) -> Json<Vec<TokenMeta>> {
    Json(lock(&app.tokens).list_for(&app.principal().workspace))
}

/// `POST /tokens`: mint one token for one device and a fixed tool set, permanent unless the
/// request gives it a lifetime.
///
/// The answer is the only time the plaintext exists outside the operator's client: the registry
/// keeps its SHA-256, the list reports metadata only, and the audit line names the device and never
/// the token.
pub(super) async fn create_token(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<CreateToken>,
) -> Result<(StatusCode, Json<CreatedToken>), ApiError> {
    let principal = workspace::admin_principal(&app, &session).await?;
    // The failure audit names the requested device when the request named one; an aggregate token
    // names none, so its refusal is a scope fact, not a device fact.
    let audit_id = request.device_id.as_deref().and_then(audit_device_id);
    let scope = match (request.device_id, request.device_ids) {
        (Some(device_id), None) => crate::tokens::TokenScope::Device(device_id),
        (None, Some(device_ids)) => crate::tokens::TokenScope::Devices(device_ids),
        (Some(_), Some(_)) => {
            return Err(app
                .deny(
                    audit_id.as_deref(),
                    ApiError::bad_request("ambiguous_scope"),
                )
                .await)
        }
        (None, None) => {
            return Err(app
                .deny(
                    audit_id.as_deref(),
                    ApiError::bad_request("device_required"),
                )
                .await)
        }
    };
    // Resolve the registry before taking the token lock: the closure must not hold a second lock.
    // Only devices owned by the verified principal may be named in a minted token.
    let known: std::collections::BTreeSet<String> = lock(&app.devices)
        .list_for(&principal.workspace)
        .into_iter()
        .map(|device| device.id)
        .collect();

    // The static registry is accepted offline, exactly as before. A name outside it is a plugin
    // tool, and a plugin tool is a device fact: only the device that advertises it can vouch for it.
    let plugin_tools: Vec<String> = request
        .tools
        .iter()
        .filter(|tool| summrise_core::registry::tool(tool).is_none())
        .cloned()
        .collect();
    let mut advertised_tools = std::collections::BTreeSet::new();
    if let Some(tool) = plugin_tools.first() {
        match &scope {
            // An aggregate token's scope is one list applied to every device, and v1 keeps it on
            // the static registry. A plugin tool is per-device, so this refusal says so.
            crate::tokens::TokenScope::Devices(_) => {
                let refusal = ApiError::bad_request("unknown_tool").saying(format!(
                    "plugin tools are per-device in v1; mint a token for the device that advertises \
                     {tool}"
                ));
                return Err(app.deny(audit_id.as_deref(), refusal).await);
            }
            crate::tokens::TokenScope::Device(device_id) => {
                if !known.contains(device_id) {
                    return Err(app
                        .deny(audit_id.as_deref(), ApiError::not_found("unknown_device"))
                        .await);
                }
                // The same read the catalogue route makes: the device's own `tools/list`, with the
                // operator's scope. No cache, so the check sees what the device advertises now.
                let live = match read_live_tools(&app, device_id).await {
                    Ok(live) => live,
                    Err(LiveToolsError::Unavailable) => {
                        let refusal = ApiError::bad_request("unknown_tool").saying(format!(
                            "the machine is not connected, so the console cannot check {tool}; \
                             connect the machine, then mint the token"
                        ));
                        return Err(app.deny(audit_id.as_deref(), refusal).await);
                    }
                    Err(LiveToolsError::Timeout) => {
                        let refusal = ApiError::bad_request("unknown_tool").saying(format!(
                            "the device did not answer while the console checked {tool}; connect \
                             the machine, then mint the token"
                        ));
                        return Err(app.deny(audit_id.as_deref(), refusal).await);
                    }
                    Err(LiveToolsError::Malformed) => {
                        let refusal = ApiError::bad_request("unknown_tool").saying(
                            "the device sent a tool list this console cannot read; update the \
                             device, then mint the token",
                        );
                        return Err(app.deny(audit_id.as_deref(), refusal).await);
                    }
                };
                let advertised: std::collections::BTreeSet<&str> = live
                    .iter()
                    .filter_map(|tool| tool.get("name").and_then(Value::as_str))
                    .collect();
                for tool in &plugin_tools {
                    if !advertised.contains(tool.as_str()) {
                        let refusal = ApiError::bad_request("unknown_tool").saying(format!(
                            "the device does not advertise {tool}; connect it and try again"
                        ));
                        return Err(app.deny(audit_id.as_deref(), refusal).await);
                    }
                    advertised_tools.insert(tool.clone());
                }
            }
        }
    }

    // Read the epoch before taking the token lock: one lock at a time, as every mutation here does.
    let grant_epoch = app.workspace().grant_epoch;
    let created = lock(&app.tokens).create_for(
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
            // claim a role the session that minted it does not hold.
            role: Some(principal.role),
        },
        |id| known.contains(id),
        (app.now)(),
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
            return Err(app.deny(audit_id.as_deref(), refusal).await);
        }
    };

    // The consent is an authorization fact, as it is on a grant: a later review must find it.
    let created_device = (!meta.device_id.is_empty()).then_some(meta.device_id.as_str());
    app.record(
        "token",
        created_device,
        StatusCode::CREATED,
        Some(consent_detail(meta.allow_destructive)),
    )
    .await;
    // The token list the page holds changed with this write.
    app.audit.publish_tokens_changed();

    Ok((StatusCode::CREATED, Json(CreatedToken { meta, token })))
}

/// `POST /tokens/:id/rotate`: replace one token's secret in one write, keeping its scope.
///
/// The answer is the create shape: the new record's public facts and the one and only copy of the
/// new secret. The audit tells the replacement as two facts of the same action — a creation with the
/// replacement's consent and a revocation of the old record (`rotated`) — both naming the device.
pub(super) async fn rotate_token(
    State(app): State<AppState>,
    Path(id): Path<String>,
    session: OperatorSession,
) -> Result<(StatusCode, Json<CreatedToken>), ApiError> {
    let principal = workspace::admin_principal(&app, &session).await?;
    let rotated = lock(&app.tokens)
        .rotate_for(&id, (app.now)(), &principal.workspace)
        .map_err(|error| match error {
            TokenError::WorkspaceDenied(code) => ApiError::forbidden(code),
            _ => ApiError::internal(),
        })?;
    let Some((meta, token)) = rotated else {
        return Err(ApiError::not_found("no_such_token"));
    };

    // The consent is an authorization fact, as it is on a creation: a later review must find it.
    app.record(
        "token",
        Some(&meta.device_id),
        StatusCode::CREATED,
        Some(consent_detail(meta.allow_destructive)),
    )
    .await;
    // The old record is gone from the file before this response is built: the same device's
    // revocation is the withdrawal half of the replacement, not a second operator action.
    app.record(
        "token_revoke",
        Some(&meta.device_id),
        StatusCode::CREATED,
        Some("rotated"),
    )
    .await;
    // One invalidation for the replacement: the page rereads the whole list either way.
    app.audit.publish_tokens_changed();

    Ok((StatusCode::CREATED, Json(CreatedToken { meta, token })))
}

/// `DELETE /tokens/:id`: revoke one token. The record is removed, so its next request is 401.
pub(super) async fn revoke_token(
    State(app): State<AppState>,
    Path(id): Path<String>,
    session: OperatorSession,
) -> Result<StatusCode, ApiError> {
    let principal = workspace::admin_principal(&app, &session).await?;
    let removed = lock(&app.tokens)
        .revoke_for_owner(&id, &principal.workspace)
        .map_err(|error| match error {
            TokenError::WorkspaceDenied(code) => ApiError::forbidden(code),
            _ => ApiError::internal(),
        })?;
    let Some(token) = removed else {
        return Err(ApiError::not_found("no_such_token"));
    };
    app.record(
        "token_revoke",
        Some(&token.device_id),
        StatusCode::NO_CONTENT,
        None,
    )
    .await;
    app.audit.publish_tokens_changed();
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::workspace_test_support::*;

    /// Every write to the token store invalidates the names the page holds: a creation, a rotation
    /// (a creation and a revocation in one action) and a revocation.
    #[tokio::test]
    async fn every_token_write_publishes_a_token_event() {
        let fixture = Fixture::new("token-events");
        let session = fixture.authenticate().await;
        let (device_id, _channel) = fixture.register(&signing_key(0xa1)).await;
        let mut live = fixture.console.inner.audit.follow();

        let (id, _secret) = fixture
            .create_device_token_with_id(&session, &device_id)
            .await;
        assert_eq!(
            next_named(&mut live, "token"),
            serde_json::json!({ "token": true })
        );

        let (status, rotated) = send(
            fixture.app(),
            post_json_bearer(
                &format!("/tokens/{id}/rotate"),
                &session,
                serde_json::json!({}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{rotated}");
        assert_eq!(
            next_named(&mut live, "token"),
            serde_json::json!({ "token": true })
        );
        let rotated_id = rotated["id"]
            .as_str()
            .expect("the rotated record id")
            .to_owned();

        let (status, _) = send(
            fixture.app(),
            delete_bearer(&format!("/tokens/{rotated_id}"), &session),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            next_named(&mut live, "token"),
            serde_json::json!({ "token": true })
        );
    }
}

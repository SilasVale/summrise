//! Test-only seeding seams for the console's kept-route tests.
//!
//! C5b M3b moved enrollment, device registration, grants and token minting onto the control role
//! (C3), and the console's routes for them are gone (C3b). The console rows that the later slices
//! still own — the device channel, the MCP doors, the terminal stream, `/journal/*`, `/audit*` and
//! the `/ops/*` surface — still need devices, grants and tokens to exist. Their integration tests
//! seed those stores here instead of through the removed HTTP routes, because the console cannot
//! mount the control router (`summrise_control::{serve, preauth, token, identity}` are not part of
//! the console's world) and `Console::inner` is crate-private.
//!
//! **This module is test-only and transitional.** Nothing in production calls it; the binary
//! never mounts it, it is not a route and it is not part of `registered_route_paths` or the route
//! document. It exists only for `tests/**` and `#[cfg(test)]` callers and retires with the console
//! (C5d/C5e) and with the kept routes' own handoff to the hub entry (S3/S4/S4b/S5/C5c).
//!
//! No handler policy or validation lives here: each function constructs *valid* store state
//! through the moved domain APIs and records the same audit facts the removed handler recorded.
//! Tests that assert a handler's refusal (a bad token name, a policy denial, a revoked scope) are
//! control-lane tests and are listed in the handoff ledger, not rewritten through this seam.

use axum::http::StatusCode;
use serde_json::Value;

use crate::grants::{self, GrantEnvelope};
use crate::tokens::{Draft, TokenScope};
use crate::workspace::Role;
use crate::Console;

/// The local workspace as the console currently holds it.
fn workspace_state(console: &Console) -> crate::workspace::Workspace {
    console
        .inner
        .workspace
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// Map a domain error to the test helper's `Err` text.
fn refusal(error: impl std::fmt::Debug) -> String {
    format!("{error:?}")
}

/// Register one device in the local workspace with its channel token, as `POST /devices` did:
/// the registry row (with the token hash), one `register` audit row and the fleet-changed fact.
///
/// `public_key` is the device's Ed25519 public key as lowercase hex; its canonical id is derived
/// from the key, exactly as registration canonicalised it. Returns the registered device id.
pub async fn seed_device(
    console: &Console,
    public_key: &str,
    name: Option<&str>,
    token: &[u8; 32],
    now_ms: u64,
) -> Result<String, String> {
    let device = {
        let mut registry = console
            .inner
            .devices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        registry
            .register(
                public_key,
                public_key,
                name.map(str::to_owned),
                token,
                now_ms,
            )
            .map_err(refusal)?
    };
    console
        .inner
        .record("register", Some(&device.id), StatusCode::OK, None)
        .await;
    console.inner.audit.publish_fleet_changed();
    Ok(device.id)
}

/// Mint one outstanding enrollment code for the local workspace, as `POST /enroll` did.
///
/// No console route holds the enrollment-code store any more (the pre-auth `/devices` door is
/// control's), so this opens the same persisted store at the console's data directory, issues one
/// code through the domain API and records the `enroll` audit row. It exists for a kept-route test
/// that needs pending enrollment state; nothing in the console reads it back.
pub async fn seed_enrollment_code(console: &Console, now_ms: u64) -> Result<(String, u64), String> {
    let workspace = console.inner.workspace_id();
    let mut codes = crate::codes::EnrollmentCodes::load(&console.inner.data).map_err(refusal)?;
    let issued = codes.issue_for(now_ms, &workspace).map_err(refusal)?;
    console
        .inner
        .record("enroll", None, StatusCode::OK, None)
        .await;
    Ok(issued)
}

/// Sign one grant for `device_id`, as `POST /grants` did: the envelope the device verifies, with
/// the subkey certificate beside it when one signed, plus the one `grant` audit row.
///
/// The caller is an operator/admin session in the tests that use it; the role guard is not
/// repeated here, and the device must already be registered in the local workspace.
pub async fn seed_grant(
    console: &Console,
    device_id: &str,
    tools: &[&str],
    expires_in_s: u64,
    allow_destructive: bool,
    now_ms: u64,
) -> Result<Value, String> {
    let workspace = console.inner.workspace_id();
    let known = console
        .inner
        .devices
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get_for(device_id, &workspace)
        .is_some();
    if !known {
        return Err(format!("unknown_device: {device_id}"));
    }
    let epoch = console
        .inner
        .channels
        .supports_control(device_id)
        .then_some(workspace_state(console).grant_epoch);
    let signed = grants::sign_for_device_configured(
        &console.inner.grant_key,
        console.inner.subkey.as_ref(),
        device_id,
        tools.iter().map(|tool| (*tool).to_owned()).collect(),
        expires_in_s,
        allow_destructive,
        now_ms,
        epoch,
    )
    .map_err(refusal)?;
    console
        .inner
        .record(
            "grant",
            Some(&signed.grant.device_id),
            StatusCode::OK,
            Some(crate::http::consent_detail(signed.grant.allow_destructive)),
        )
        .await;
    let mut body = serde_json::to_value(GrantEnvelope {
        grant: signed.grant,
        signature: crate::hex::encode(&signed.signature.to_bytes()),
    })
    .expect("a grant envelope is a wire shape");
    if let Some(certificate) = &signed.subkey {
        body["subkey"] = certificate.to_value();
    }
    Ok(body)
}

/// Mint one permanent token, as `POST /tokens` did: the store row, the one `token` audit row, the
/// tokens-changed fact and the create answer with the one plaintext copy of the secret.
///
/// `device_id` names a per-device token (`/mcp/<id>`); `device_ids` names an aggregate token
/// (`/mcp/all`). Exactly one must be supplied. `advertised_tools` are the plugin tools the named
/// device advertises (the removed handler read them from the device's live `tools/list`); the
/// static registry is always accepted.
#[allow(clippy::too_many_arguments)]
pub async fn seed_token(
    console: &Console,
    name: &str,
    device_id: Option<&str>,
    device_ids: Option<&[String]>,
    tools: &[&str],
    advertised_tools: &[&str],
    allow_destructive: bool,
    expires_in_s: Option<u64>,
    role: Role,
    now_ms: u64,
) -> Result<Value, String> {
    let principal_workspace = console.inner.workspace_id();
    let scope = match (device_id, device_ids) {
        (Some(device_id), None) => TokenScope::Device(device_id.to_owned()),
        (None, Some(device_ids)) => TokenScope::Devices(device_ids.to_vec()),
        _ => return Err("exactly one of device_id and device_ids".to_owned()),
    };
    let known: std::collections::BTreeSet<String> = console
        .inner
        .devices
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .list_for(&principal_workspace)
        .into_iter()
        .map(|device| device.id)
        .collect();
    let epoch = workspace_state(console).grant_epoch;
    let draft = Draft {
        name: name.to_owned(),
        scope,
        tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
        advertised_tools: advertised_tools
            .iter()
            .map(|tool| (*tool).to_owned())
            .collect(),
        allow_destructive,
        expires_in_s,
        grant_epoch: Some(epoch),
        role: Some(role),
    };
    let created = {
        let mut tokens = console
            .inner
            .tokens
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        tokens.create_for(draft, |id| known.contains(id), now_ms, &principal_workspace)
    }
    .map_err(refusal)?;
    let (meta, token) = created;
    let created_device = (!meta.device_id.is_empty()).then_some(meta.device_id.as_str());
    console
        .inner
        .record(
            "token",
            created_device,
            StatusCode::CREATED,
            Some(crate::http::consent_detail(meta.allow_destructive)),
        )
        .await;
    console.inner.audit.publish_tokens_changed();
    let mut body = serde_json::to_value(&meta).map_err(refusal)?;
    body["token"] = Value::String(token);
    Ok(body)
}

/// Mint one join code for the local workspace at `role`, as `POST /members/join-codes` did, so a
/// kept `/join` test can redeem it: the store row plus the one `workspace.join_code` audit row.
pub async fn seed_join_code(
    console: &Console,
    role: Role,
    now_ms: u64,
) -> Result<(String, u64), String> {
    let workspace = console.inner.workspace_id();
    let issued = {
        let mut joins = console
            .inner
            .joins
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        joins.issue(now_ms, &workspace, role)
    }
    .map_err(refusal)?;
    console
        .inner
        .record(
            "workspace.join_code",
            None,
            StatusCode::OK,
            Some("join-code-issued"),
        )
        .await;
    Ok(issued)
}

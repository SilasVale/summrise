//! The shared assertion verifier of the entry door: the one root-signature /
//! workspace / window pass every entry verifier shares.
//!
//! `verify_assertion` is the identity-mapping read the http and stream halves run
//! (root signature, workspace, validity window; the holder proof is not checked
//! there - the entry already checked it offline before forwarding).
//! `check_assertion` is the same pass with the route door's current-epoch term,
//! which `route_grant`'s credential check opts into. The dispatch in [`super`]
//! re-exports `verify_assertion` at its original path; the three halves import it
//! from there.

use ed25519_dalek::Signature;
use serde_json::Value;
use summrise_protocol::principal::{AssertionEnvelope, Role};

use crate::hex;
use crate::http::AppState;
use crate::workspace::{PrincipalId, Role as ConsoleRole};

use super::EntryPrincipal;

/// Verify one assertion envelope against this console's own workspace root key.
///
/// The holder proof is not checked here: the entry already checked it offline before forwarding,
/// and this is an identity mapping for the handler that runs next, not an authorization decision.
/// The root signature, the workspace and the validity window are.
pub(crate) fn verify_assertion(
    app: &AppState,
    text: &str,
    now_ms: u64,
) -> Result<EntryPrincipal, &'static str> {
    if text.len() > 4096 {
        return Err("malformed");
    }
    let value: Value = serde_json::from_str(text).map_err(|_| "malformed")?;
    let envelope = AssertionEnvelope::from_value(&value).map_err(|_| "malformed")?;
    check_assertion(app, &envelope, now_ms, false)
}

/// The one root-signature / workspace / window pass both entry verifiers share.
///
/// `require_current_epoch` is the route door's addition: only there is an assertion whose
/// grant epoch is not the workspace's current epoch refused whole (a lower epoch is stale, a
/// higher one is a signed fact this console has not adopted - neither mints a route). The
/// identity-mapping caller keeps its existing byte-for-byte answer without the epoch term.
pub(super) fn check_assertion(
    app: &AppState,
    envelope: &AssertionEnvelope,
    now_ms: u64,
    require_current_epoch: bool,
) -> Result<EntryPrincipal, &'static str> {
    let signature = hex::decode_64(&envelope.signature).ok_or("malformed")?;
    app.grant_key
        .verifying_key()
        .verify_strict(
            envelope.canonical_message().as_bytes(),
            &Signature::from_bytes(&signature),
        )
        .map_err(|_| "bad_assertion")?;
    let workspace = app
        .workspace
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    if envelope.assertion.workspace != workspace.id.as_hex() {
        return Err("workspace_mismatch");
    }
    let skew = summrise_core::grant::CLOCK_SKEW_MS as u64;
    if now_ms.saturating_add(skew) < envelope.assertion.issued_at_ms {
        return Err("not_yet_valid");
    }
    if now_ms.saturating_sub(skew) >= envelope.assertion.expires_at_ms {
        return Err("expired");
    }
    if require_current_epoch && envelope.assertion.grant_epoch != workspace.grant_epoch {
        return Err("bad_assertion");
    }
    let role = match envelope.assertion.role {
        Role::Member => ConsoleRole::Member,
        Role::Operator => ConsoleRole::Operator,
        Role::Admin => ConsoleRole::Admin,
    };
    let principal = PrincipalId::from_hex(&envelope.assertion.principal).ok_or("malformed")?;
    Ok(EntryPrincipal {
        email: None,
        role,
        principal,
    })
}

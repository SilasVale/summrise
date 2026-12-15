//! Entry-side principal verification shared by `/mcp` and principal-compat `/mcp/:device`.
//!
//! The entry verifies the holder proof as a fact before forwarding; the target still runs its own
//! admission. Both `/mcp` and `/mcp/:device` bind the proof to the inner JSON-RPC request
//! (`Mcp`), the binding every target and self admission pass checks on the forwarded credential.

use axum::response::{IntoResponse, Response};

use summrise_protocol::{PrincipalCredential, SubkeyCertificate};

use super::state::McpState;
use super::wire::WireError;
use crate::principal::{AssertionContext, RequestBinding};

/// Why the entry refused a principal before any route or dial.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrincipalGateError {
    /// The host has no workspace pin: closed `503 unavailable`.
    Unavailable,
    /// The assertion names another workspace: closed `403 unknown` (no oracle).
    Unknown,
    /// The signature, holder proof, epoch, audience, replay or binding failed: `403 unauthorized`.
    Unauthorized,
}

impl PrincipalGateError {
    /// The closed wire refusal.
    pub(crate) fn into_response(self) -> Response {
        match self {
            PrincipalGateError::Unavailable => {
                WireError::unavailable("unavailable").into_response()
            }
            PrincipalGateError::Unknown => WireError::forbidden("unknown").into_response(),
            PrincipalGateError::Unauthorized => {
                WireError::forbidden("unauthorized").into_response()
            }
        }
    }
}

/// Verify one principal for `target_peer` at the entry: pin, workspace, key chain, proof binding
/// and replay. `binding` is `Mcp` over the request the target will receive.
pub(crate) fn verify_principal_at_entry(
    state: &McpState,
    credential: &PrincipalCredential,
    certificate: Option<&SubkeyCertificate>,
    binding: &RequestBinding<'_>,
    target_peer: &str,
    now_ms: u64,
) -> Result<(), PrincipalGateError> {
    let Some((workspace, epoch)) = state.workspace_pin.as_ref() else {
        return Err(PrincipalGateError::Unavailable);
    };
    let claims = &credential.assertion.assertion;
    if claims.workspace != *workspace {
        return Err(PrincipalGateError::Unknown);
    }
    let trust = state
        .route_trust
        .as_ref()
        .ok_or(PrincipalGateError::Unauthorized)?;
    let key = trust
        .document_key(certificate, claims.grant_epoch, now_ms)
        .map_err(|_| PrincipalGateError::Unauthorized)?;
    let target = format!("mcp:{target_peer}");
    let context = AssertionContext {
        workspace_pin: Some((workspace.as_str(), *epoch)),
        target: &target,
        now_ms,
        enforce_max_age: crate::remote::c4_max_age_enabled(),
        enforce_confirm: crate::remote::c4_epoch_confirm_enabled(),
        // The hub's pin came from the control role's opened workspace, not an unverified frame.
        pin_confirmed: true,
    };
    crate::principal::verify_with_key_for_request(
        credential,
        context,
        binding,
        &state.replay,
        Some(&key),
    )
    .map(|_| ())
    .map_err(|_| PrincipalGateError::Unauthorized)
}

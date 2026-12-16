//! The shared refusal vocabulary the audit/journal reads and the journal exchange use.
//!
//! Split from `http.rs` as the contiguous block from `requested_arguments` to
//! `invalid_protocol_request`; the console's MCP transports and the request readers they used
//! retired in S5 P3. What remains is what the audit/journal routes and the device-scope transaction
//! book still name: the operator scope, the owned-address guard and the unknown-device refusal.

use super::*;

/// The address-shaped guard for a stream or journal cursor: a missing id keeps the existing 404,
/// while an id owned by another workspace maps the module's denial enum to `forbidden(code)` — the
/// same wire shape `subscribe_for`/`events_after_for` use at the store level. No B content crosses.
pub(super) fn owned_address(
    app: &AppState,
    device_id: &str,
    code: &'static str,
) -> Result<(), ApiError> {
    match app.device_for(&app.principal(), device_id, code) {
        Ok(_) => Ok(()),
        Err(error) if error.code() == code => Err(ApiError::forbidden(code)),
        Err(error) => Err(error),
    }
}

/// The 404 for a door that names no machine: a wrong id, not a credential problem.
pub(super) fn unknown_device(device_id: &str) -> ApiError {
    ApiError::not_found("unknown_device").saying(format!(
        "there is no machine {} in this console's fleet; check the id on the Machines page",
        short_device_id(device_id)
    ))
}

/// The operator's own scope on one device: every tool, destructive allowed.
///
/// One shape, built once, so the operator's reads and the journal exchange share the same
/// authority.
pub(super) fn operator_scope(device_id: &str) -> crate::channels::TokenScope {
    crate::channels::TokenScope {
        token_id: "operator".to_owned(),
        device_id: device_id.to_owned(),
        scopes: vec!["*".to_owned()],
        allow_destructive: true,
        expires_at_ms: None,
        claims: None,
    }
}

/// A device id as the page writes it: the first twelve characters and an ellipsis when cut.
///
/// A 64-hex id in a sentence is unreadable, and this is the same short form the token list's Scope
/// cell prints.
pub(super) fn short_device_id(device_id: &str) -> String {
    let mut chars = device_id.chars();
    let short: String = chars.by_ref().take(12).collect();
    if chars.next().is_some() {
        format!("{short}…")
    } else {
        short
    }
}

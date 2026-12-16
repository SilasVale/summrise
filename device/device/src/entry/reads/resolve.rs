//! Device resolution for the J reads: ownership-only, console parity (R2), and one identical
//! 404 for every miss (anti-oracle).
//!
//! Resolution accepts the wire id in either hex case (`audit_device_id` canonicalises it) and looks
//! it up in the hub workspace's registry by ownership only: `devices.get_for(wire, workspace)`.
//! It deliberately does **not** run the token door's call-policy (`resolve_wire_device`), because
//! the console's J reads never did and a policy-refused device stayed readable there. A malformed
//! id, an unknown id and another workspace's id all produce the exact same 404 bytes; the body
//! names no presented id and no workspace.

use summrise_control::serve::wire::audit_device_id;
use summrise_control::ApiError;

use super::ReadState;
use crate::entry::mcp::control::DeviceRef;

/// The one 404 every unresolved device gets. Its body is byte-identical for malformed, unknown,
/// foreign-workspace and not-in-fleet ids: it never echoes the presented value.
pub(crate) fn unknown_device() -> ApiError {
    ApiError::not_found("unknown_device").saying(
        "there is no machine with that id in this hub's fleet; check the id on the Machines page",
    )
}

/// Resolve `?device=` to the canonical target, or the identical anti-oracle 404.
pub(crate) fn resolve(reads: &ReadState, presented: &str) -> Result<DeviceRef, ApiError> {
    let Some(wire_id) = audit_device_id(presented) else {
        return Err(unknown_device());
    };
    reads
        .control
        .resolve_device(&wire_id)
        .ok_or_else(unknown_device)
}

/// Parse the required `?device=` of the three target reads: absent is the 400 `device_required`;
/// anything else resolves or gets the identical 404.
#[allow(clippy::result_large_err)] // the closed error answer is the wire Response every door returns
pub(crate) fn required_device(
    reads: &ReadState,
    presented: Option<&str>,
) -> Result<DeviceRef, axum::response::Response> {
    use axum::response::IntoResponse as _;

    let Some(presented) = presented else {
        return Err(ApiError::bad_request("device_required")
            .saying("name the machine whose journal to read; ?device= takes its id")
            .into_response());
    };
    resolve(reads, presented).map_err(|error| error.into_response())
}

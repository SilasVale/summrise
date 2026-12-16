//! A remote frame and the grant it carries, admitted once for every transport.
//!
//! Two transports deliver the same frame — the console's outbound WebSocket and a mesh channel —
//! and both must reach the same decision about it: the signature against the console key compiled
//! into this device, the device the grant names, its expiry with the clock-skew allowance, and the
//! tool a `tools/call` asks for. The decision lives here, in one function, so a rule fixed on one
//! transport cannot stay broken on the other.
//!
//! The frame is `{"id","mcp":{...},"grant":{"grant":{...},"signature":"..."}}`, exactly what the
//! console sends, and the device answers `{"id","result"|"error"}`. The grant is optional here so
//! that a frame which carries none is a typed refusal the caller can audit, rather than a frame
//! that cannot be correlated with its answer.

pub(crate) use summrise_protocol::{
    Frame as RemoteFrame, GrantEnvelope, PrincipalCredential, TokenScope, MAX_CREDENTIAL_BYTES,
};

mod admission;
mod doors;
mod helpers;
mod nonce;
mod pass;
mod refusal;
mod route;

#[cfg(test)]
pub(crate) use admission::admit_max_age_with;
pub(crate) use admission::{
    admit_max_age, c1_verify_enabled, c4_epoch_confirm_enabled, c4_max_age_enabled,
    grant_key_from_process, p5_mesh_enabled, GRANT_REFUSAL_CODE,
};
pub(crate) use doors::{admit_principal, role_permitted, Admitted, PeerDoor, PrincipalDoor};
pub(crate) use helpers::{jsonrpc_error, requested_tool};
pub(crate) use nonce::NonceLog;
pub(crate) use pass::{admit_grant_with_tool, admit_with_principal, Transport};
pub(crate) use refusal::GrantRefusal;
pub(crate) use route::{admit_mesh, admit_mesh_stream, RouteDoor, StreamAdmitted};

#[cfg(test)]
pub(crate) mod tests {
    pub(crate) use super::helpers::tests::*;
}

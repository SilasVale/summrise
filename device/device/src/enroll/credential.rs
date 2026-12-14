//! The credential a registration may carry, and the check that admits it before any write.

use ed25519_dalek::VerifyingKey;
use serde::Serialize;
use summrise_protocol::enrollment::{EnrollmentEnvelope, EnrollmentError};

/// The shape `<data>/console-token.json` holds: exactly the two values the channel needs.
#[derive(Serialize)]
pub(super) struct TokenFile<'a> {
    pub(super) id: &'a str,
    pub(super) token: &'a str,
    /// The verified credential, additive: an old reader ignores it and a legacy file has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) enrollment: Option<&'a EnrollmentEnvelope>,
}

/// Verify a credential's signature and its two names for one identity before any write.
///
/// Both the node and the peer key must be this device's id; the signature must be the pinned
/// console key's over the canonical message. Nothing here logs an id or a workspace, and the
/// returned pin is the only thing that carries them forward.
pub(crate) fn verify_credential(
    envelope: &EnrollmentEnvelope,
    own_id: &str,
    key: &VerifyingKey,
) -> Result<(), EnrollmentError> {
    if envelope.enrollment.node != own_id {
        return Err(EnrollmentError::NodeMismatch);
    }
    if envelope.enrollment.peer_key != own_id {
        return Err(EnrollmentError::KeyMismatch);
    }
    let bytes = summrise_mesh::keys::hex_decode(&envelope.signature)
        .ok()
        .and_then(|bytes| <[u8; 64]>::try_from(bytes).ok())
        .ok_or(EnrollmentError::BadSignature)?;
    let signature = ed25519_dalek::Signature::from_bytes(&bytes);
    key.verify_strict(envelope.canonical_message().as_bytes(), &signature)
        .map_err(|_| EnrollmentError::BadSignature)?;
    Ok(())
}

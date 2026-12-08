//! The console's half of the P3-2 enrollment credential.
//!
//! The credential is identity, not a grant: it binds the verified workspace, the registered node
//! id and that node's peer key, and carries the epoch floor at issue (design D5). The key that
//! signs it is the console's grant key — the same key the device pins at build time — so a device
//! can verify the triple before it writes anything. Minting is pure: no store is read or written
//! here, and no audit row is added; the caller's one record still owns the call.
//!
//! The `SUMMRISE_P3_CLAIMS=1` flag is the rollout gate. With it off the registration response is
//! byte-for-byte today's shape; an old device ignores the additive member with it on. The member
//! is the P3-1 envelope itself, so both the registration answer and the stored token file carry
//! `enrollment: { enrollment: {v, workspace, node, peer_key, grant_epoch, issued_at_ms}, signature }`
//! and one dual-read type serves both.

use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use summrise_protocol::enrollment::{EnrollmentEnvelope, EnrollmentError, EnrollmentV1};

/// The flag that turns the new claims on. Only the literal `"1"` is on: no trimming, no case
/// folding, so no off-path spelling can change the wire.
const CLAIMS_ENV: &str = "SUMMRISE_P3_CLAIMS";

/// Whether this console emits the signed credential.
pub(crate) fn claims_enabled() -> bool {
    std::env::var(CLAIMS_ENV).ok().as_deref() == Some("1")
}

/// Sign a validated `(workspace, node, peer key)` credential with the console's grant key.
///
/// All four facts come from the verified registry/stores, never from a request body: a caller can
/// prove possession of a key and spend a code, but cannot name the workspace or the epoch.
pub(crate) fn mint(
    grant_key: &SigningKey,
    workspace: &str,
    node: &str,
    peer_key: &str,
    grant_epoch: u64,
    issued_at_ms: u64,
) -> Result<EnrollmentEnvelope, EnrollmentError> {
    let enrollment = EnrollmentV1::new(workspace, node, peer_key, grant_epoch, issued_at_ms)?;
    let signature = crate::hex::encode(
        &grant_key
            .sign(enrollment.canonical_message().as_bytes())
            .to_bytes(),
    );
    Ok(EnrollmentEnvelope {
        enrollment,
        signature,
    })
}

/// Verify a credential against the public key the caller pins.
///
/// This is the console-side twin of the device's check, exported so a test can prove that the
/// device's pinned key verifies what this console minted. The signature is checked before any
/// field is believed; a mismatch is a fieldless [`EnrollmentError`] whose message names no id,
/// workspace or signature.
pub fn verify(
    key: &VerifyingKey,
    envelope: &EnrollmentEnvelope,
    expected_workspace: &str,
    expected_node: &str,
) -> Result<(), EnrollmentError> {
    let signature =
        crate::hex::decode_64(&envelope.signature).ok_or(EnrollmentError::BadSignature)?;
    let signature = ed25519_dalek::Signature::from_bytes(&signature);
    key.verify_strict(envelope.canonical_message().as_bytes(), &signature)
        .map_err(|_| EnrollmentError::BadSignature)?;
    if envelope.enrollment.workspace != expected_workspace
        || envelope.enrollment.node != expected_node
        || envelope.enrollment.peer_key != expected_node
    {
        return Err(EnrollmentError::NodeMismatch);
    }
    Ok(())
}

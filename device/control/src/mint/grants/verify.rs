//! Grant verification: a presented envelope is checked against the console's configured
//! authority (the pinned root, or the deployment's epoch subkey through its certificate),
//! this device, the clock and the workspace epoch.

use ed25519_dalek::{SigningKey, VerifyingKey};

use super::GrantEnvelope;

/// Why a grant presented to the proxy was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum VerifyError {
    /// The signature is absent, malformed, or not the console's.
    BadSignature,
    /// The grant is authentic but names a different device than the request.
    DeviceMismatch,
    /// The grant is authentic but has reached its expiry.
    Expired,
    /// The grant is authentic and live, but was minted before the workspace's last revocation.
    StaleEpoch,
}

/// Which key a presented grant's signature verified under.
///
/// The console tells the device which certificate to expect beside the forwarded grant: the root
/// (no certificate — the default deployment and every legacy grant) or the deployment's configured
/// epoch subkey. It is a statement about a signature that already verified, never a permission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifyAuthority {
    /// The workspace root key: the pin every device already carries.
    Root,
    /// The deployment's configured epoch subkey, admitted only through its certificate.
    Subkey,
}

/// Verify a presented grant against the console's own public key, this device and the clock.
///
/// The signature is checked first: an expired or misaddressed grant that is not authentic is a
/// signature failure, and the proxy must not act on any of its fields before that passes. The
/// pinned root signs first — every grant that predates the epoch subkey stays acceptable under
/// it — and a grant the root did not sign is then allowed only as the configured subkey's,
/// through the certificate the console holds: chain-checked against the root at the grant's own
/// epoch (epoch 0 is never subkey-signed) with the configured key named. Any failure is the same
/// closed signature refusal; "no subkey configured" means the root is the only authority.
pub fn verify_configured(
    grant_key: &SigningKey,
    subkey: Option<&crate::assertion::Subkey>,
    envelope: &GrantEnvelope,
    device_id: &str,
    now_ms: u64,
    current_epoch: u64,
) -> Result<VerifyAuthority, VerifyError> {
    verify_with(
        &grant_key.verifying_key(),
        subkey,
        envelope,
        device_id,
        now_ms,
        current_epoch,
    )
}

/// Verify a presented grant against the pinned root's public half and the configured epoch
/// subkey. This is the control role's entry point: the hub holds no root seed, only the root
/// anchor the subkey chains to (and the legacy root-signed grants verify against it).
pub fn verify_anchored(
    root_anchor: &VerifyingKey,
    subkey: Option<&crate::assertion::Subkey>,
    envelope: &GrantEnvelope,
    device_id: &str,
    now_ms: u64,
    current_epoch: u64,
) -> Result<VerifyAuthority, VerifyError> {
    verify_with(
        root_anchor,
        subkey,
        envelope,
        device_id,
        now_ms,
        current_epoch,
    )
}

fn verify_with(
    root_anchor: &VerifyingKey,
    subkey: Option<&crate::assertion::Subkey>,
    envelope: &GrantEnvelope,
    device_id: &str,
    now_ms: u64,
    current_epoch: u64,
) -> Result<VerifyAuthority, VerifyError> {
    let authority = if root_acceptance_arm(root_anchor, envelope) {
        // The pinned root signed it: the path every pre-subkey grant and both defaults take.
        VerifyAuthority::Root
    } else {
        // The root did not sign it. Only the configured subkey may have, and only through its
        // certificate: the chain is checked against the root this path already pins, bound to
        // the grant's own epoch, and the key it names must be the configured one. Any failure
        // is the same closed signature refusal; no field is believed before this passes.
        let Some(subkey) = subkey else {
            return Err(VerifyError::BadSignature);
        };
        if envelope.grant.grant_epoch == 0 {
            return Err(VerifyError::BadSignature);
        }
        let chained = subkey
            .certificate
            .verify_chain(
                root_anchor,
                subkey.min_epoch,
                envelope.grant.grant_epoch,
                now_ms,
            )
            .map_err(|_| VerifyError::BadSignature)?;
        if chained != subkey.key.verifying_key() {
            return Err(VerifyError::BadSignature);
        }
        summrise_core::grant::verify(&envelope.grant, &envelope.signature, &chained)
            .map_err(|_| VerifyError::BadSignature)?;
        VerifyAuthority::Subkey
    };

    if envelope.grant.device_id != device_id {
        return Err(VerifyError::DeviceMismatch);
    }
    if now_ms >= envelope.grant.expires_at_ms {
        return Err(VerifyError::Expired);
    }
    // Zero is a grant from a console that predates the epoch: legacy, not stale. A nonzero epoch
    // must be the workspace's own, and the refusal is the same closed-set name whoever presented it.
    if envelope.grant.grant_epoch != 0 && envelope.grant.grant_epoch != current_epoch {
        return Err(VerifyError::StaleEpoch);
    }
    Ok(authority)
}

/// **The root-acceptance arm (M4b retires it).** A grant signed by the workspace root itself,
/// with no certificate, verifies under the root anchor exactly as before the epoch subkey
/// existed. It is isolated in this one named function so M4b deletes exactly this branch and
/// leaves the subkey chain as the only authority; M4a adds no other root-accept path here or in
/// any device door.
fn root_acceptance_arm(root_anchor: &VerifyingKey, envelope: &GrantEnvelope) -> bool {
    summrise_core::grant::verify(&envelope.grant, &envelope.signature, root_anchor).is_ok()
}

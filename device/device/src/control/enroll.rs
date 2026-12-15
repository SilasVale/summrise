//! Enrollment credential issuance on the control role, ported from the console's
//! `control_plane.rs` mint.
//!
//! The credential binds the hosted workspace, the registered node id and that node's
//! peer key, and carries the epoch floor at issue. All four facts come from the
//! hosted stores, never from a request: a caller can prove possession of a key and
//! spend a code, but cannot name the workspace or the epoch. The signature is the
//! epoch subkey's, after its certificate chain-checks to the pinned root at the
//! credential's own epoch — the console mint's rule, with no root arm (this role
//! holds no root seed). Minting is pure: no store is read or written here.

use ed25519_dalek::{Signer as _, VerifyingKey};
use summrise_protocol::enrollment::{EnrollmentEnvelope, EnrollmentError, EnrollmentV1};
use summrise_protocol::subkey::Subkey;
use summrise_protocol::SubkeyCertificate;

/// The flag that turns the signed claims on at the handler layer. Only the literal
/// `"1"` is on: no off-path spelling can change the wire.
const CLAIMS_ENV: &str = "SUMMRISE_P3_CLAIMS";

/// Whether this role emits the signed credential.
pub(crate) fn claims_enabled() -> bool {
    std::env::var(CLAIMS_ENV).ok().as_deref() == Some("1")
}

/// A signed enrollment credential and the certificate its signature chains to.
pub(crate) struct MintedEnrollment {
    pub(crate) envelope: EnrollmentEnvelope,
    pub(crate) subkey: SubkeyCertificate,
}

/// Sign a validated `(workspace, node, peer key)` credential with the epoch subkey.
///
/// A subkey is believed only when its certificate chains to the pinned root at the
/// credential's own `grant_epoch` and names the configured key. Any failure is the
/// fieldless [`EnrollmentError::BadSignature`]: a broken subkey is never a silent
/// fallback — there is no other signer on this role.
pub(crate) fn mint_enrollment(
    root: &VerifyingKey,
    subkey: &Subkey,
    workspace: &str,
    node: &str,
    peer_key: &str,
    grant_epoch: u64,
    issued_at_ms: u64,
) -> Result<MintedEnrollment, EnrollmentError> {
    let enrollment = EnrollmentV1::new(workspace, node, peer_key, grant_epoch, issued_at_ms)?;
    let (signing, certificate) = summrise_protocol::subkey::subkey_signing_key(
        root,
        subkey.mint(),
        enrollment.grant_epoch,
        issued_at_ms,
    )
    .map_err(|_| EnrollmentError::BadSignature)?;
    let signature = super::hex_encode(
        &signing
            .sign(enrollment.canonical_message().as_bytes())
            .to_bytes(),
    );
    Ok(MintedEnrollment {
        envelope: EnrollmentEnvelope {
            enrollment,
            signature,
        },
        subkey: certificate,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;
    use ed25519_dalek::Verifier as _;
    use summrise_protocol::sign_subkey;

    const ROOT_SEED: [u8; 32] = [0x43; 32];
    const SUBKEY_SEED: [u8; 32] = [0x44; 32];
    const NOW: u64 = 1_700_000_000_000;
    const EPOCH: u64 = 3;

    fn root() -> SigningKey {
        SigningKey::from_bytes(&ROOT_SEED)
    }

    fn configured() -> Subkey {
        let key = SigningKey::from_bytes(&SUBKEY_SEED);
        Subkey {
            certificate: sign_subkey(&root(), EPOCH, &key.verifying_key(), NOW - 1_000),
            key,
            min_epoch: EPOCH,
        }
    }

    fn decode64(hex: &str) -> [u8; 64] {
        let mut out = [0u8; 64];
        for (index, byte) in out.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).expect("hex");
        }
        out
    }

    #[test]
    fn an_enrollment_verifies_under_the_chained_subkey() {
        let workspace = "a".repeat(32);
        let node = "d".repeat(64);
        // A device's mesh peer key is its node id: the credential binds the two equal.
        let peer_key = node.clone();
        let minted = mint_enrollment(
            &root().verifying_key(),
            &configured(),
            &workspace,
            &node,
            &peer_key,
            EPOCH,
            NOW,
        )
        .expect("mints");
        let chained = minted
            .subkey
            .verify_chain(&root().verifying_key(), EPOCH, EPOCH, NOW)
            .expect("chains");
        let signature = ed25519_dalek::Signature::from_bytes(&decode64(&minted.envelope.signature));
        assert!(
            chained
                .verify(
                    minted.envelope.enrollment.canonical_message().as_bytes(),
                    &signature
                )
                .is_ok(),
            "the enrolling device verifies the credential offline"
        );
    }

    #[test]
    fn a_broken_chain_or_a_malformed_triple_is_refused() {
        let mut broken = configured();
        broken.certificate = sign_subkey(
            &SigningKey::from_bytes(&[0x53; 32]),
            EPOCH,
            &broken.key.verifying_key(),
            NOW - 1_000,
        );
        assert_eq!(
            mint_enrollment(
                &root().verifying_key(),
                &broken,
                &"a".repeat(32),
                &"d".repeat(64),
                &"d".repeat(64),
                EPOCH,
                NOW
            )
            .err(),
            Some(EnrollmentError::BadSignature)
        );
        // Facts that do not validate never reach the signer.
        assert!(mint_enrollment(
            &root().verifying_key(),
            &configured(),
            "not-a-workspace",
            &"d".repeat(64),
            &"e".repeat(64),
            EPOCH,
            NOW
        )
        .is_err());
    }
}

//! The credential a registration may carry, and the check that admits it before any write.

use ed25519_dalek::VerifyingKey;
use serde::Serialize;
use summrise_protocol::enrollment::{EnrollmentEnvelope, EnrollmentError};
use summrise_protocol::SubkeyCertificate;

/// The shape `<data>/console-token.json` holds: exactly the two values enrollment writes (the
/// legacy filename is kept).
#[derive(Serialize)]
pub(super) struct TokenFile<'a> {
    pub(super) id: &'a str,
    pub(super) token: &'a str,
    /// The verified credential, additive: an old reader ignores it and a legacy file has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) enrollment: Option<&'a EnrollmentEnvelope>,
    /// The epoch subkey certificate beside the credential, additive like it: present
    /// exactly when a subkey signed the credential, so the boot re-verify can
    /// chain-check from this file instead of trusting only the signature. An old
    /// reader ignores it and a root-path file has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) subkey: Option<&'a SubkeyCertificate>,
}

/// Verify a credential's signature and its two names for one identity before any write.
///
/// Both the node and the peer key must be this device's id; the signature must be the pinned
/// console key's over the canonical message. Nothing here logs an id or a workspace, and the
/// returned pin is the only thing that carries them forward.
#[cfg(test)]
pub(crate) fn verify_credential(
    envelope: &EnrollmentEnvelope,
    own_id: &str,
    key: &VerifyingKey,
) -> Result<(), EnrollmentError> {
    verify_credential_chained(envelope, None, own_id, key, 0, 0)
}

/// [`verify_credential`] with the epoch-subkey carriage the answer may carry beside it.
///
/// No certificate is today's root path, byte-identical: the pinned key itself verifies.
/// A present certificate is believed only after [`SubkeyCertificate::verify_chain`]
/// against the pinned root — root signature, then the `min_epoch` floor, then epoch
/// equality against the credential's own `grant_epoch`, then expiry at `now_ms` — and
/// then it is the chained subkey, never both. A present-but-broken certificate is the
/// fieldless [`EnrollmentError::BadSignature`], the duty's one closed refusal for a
/// chain failure: never a silent root fallback.
///
/// The two callers name different clocks on purpose. The enrolment flow passes the
/// wall clock: a fresh credential presented now, whose certificate has expired or been
/// revoked, must not admit the device. The boot re-verify passes the credential's own
/// issue time: the token file is local state already admitted at enrolment, its
/// re-check is an integrity check of what was verified then, and a certificate's
/// seven-day expiry must not brick a correctly enrolled identity that has no renewal
/// path short of a fresh enrolment. The floor applies at both clocks.
pub(crate) fn verify_credential_chained(
    envelope: &EnrollmentEnvelope,
    certificate: Option<&SubkeyCertificate>,
    own_id: &str,
    root: &VerifyingKey,
    min_epoch: u64,
    now_ms: u64,
) -> Result<(), EnrollmentError> {
    if envelope.enrollment.node != own_id {
        return Err(EnrollmentError::NodeMismatch);
    }
    if envelope.enrollment.peer_key != own_id {
        return Err(EnrollmentError::KeyMismatch);
    }
    let key = crate::entry::subkey::SubkeyTrust {
        root_key: *root,
        min_epoch,
    }
    .document_key(certificate, envelope.enrollment.grant_epoch, now_ms)
    .map_err(|_| EnrollmentError::BadSignature)?;
    let bytes = summrise_mesh::keys::hex_decode(&envelope.signature)
        .ok()
        .and_then(|bytes| <[u8; 64]>::try_from(bytes).ok())
        .ok_or(EnrollmentError::BadSignature)?;
    let signature = ed25519_dalek::Signature::from_bytes(&bytes);
    key.verify_strict(envelope.canonical_message().as_bytes(), &signature)
        .map_err(|_| EnrollmentError::BadSignature)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer as _, SigningKey};
    use summrise_protocol::enrollment::EnrollmentV1;

    const ROOT_SEED: [u8; 32] = [0x71; 32];
    const SUBKEY_SEED: [u8; 32] = [0x72; 32];
    const NOW: u64 = 1_700_000_000_000;
    const WORKSPACE: &str = "abababababababababababababababab";
    const NODE: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";

    fn root() -> SigningKey {
        SigningKey::from_bytes(&ROOT_SEED)
    }

    fn subkey() -> SigningKey {
        SigningKey::from_bytes(&SUBKEY_SEED)
    }

    fn certificate(epoch: u64, issued_at_ms: u64) -> SubkeyCertificate {
        summrise_protocol::sign_subkey(&root(), epoch, &subkey().verifying_key(), issued_at_ms)
    }

    fn envelope(signer: &SigningKey, epoch: u64, issued_at_ms: u64) -> EnrollmentEnvelope {
        let body =
            EnrollmentV1::new(WORKSPACE, NODE, NODE, epoch, issued_at_ms).expect("a v1 body");
        let signature = summrise_mesh::keys::hex_encode(
            &signer.sign(body.canonical_message().as_bytes()).to_bytes(),
        );
        EnrollmentEnvelope {
            enrollment: body,
            signature,
        }
    }

    #[test]
    fn absent_certificate_is_the_root_path_and_present_one_chains() {
        let root_key = root().verifying_key();
        // Root-signed, no certificate: today's path.
        let root_signed = envelope(&root(), 3, NOW);
        verify_credential_chained(&root_signed, None, NODE, &root_key, 0, NOW)
            .expect("the root path verifies");
        verify_credential(&root_signed, NODE, &root_key).expect("the wrapper is the root path");
        // A subkey-signed credential without its certificate does not verify under the root.
        let subkey_signed = envelope(&subkey(), 3, NOW);
        assert_eq!(
            verify_credential_chained(&subkey_signed, None, NODE, &root_key, 0, NOW),
            Err(EnrollmentError::BadSignature)
        );
        // With its certificate it verifies under the chained subkey.
        verify_credential_chained(
            &subkey_signed,
            Some(&certificate(3, NOW)),
            NODE,
            &root_key,
            0,
            NOW,
        )
        .expect("the chained path verifies");
    }

    #[test]
    fn a_present_but_broken_certificate_is_refused_never_the_root_fallback() {
        let root_key = root().verifying_key();
        let subkey_signed = envelope(&subkey(), 3, NOW);
        let other_root = SigningKey::from_bytes(&[0x73; 32]);
        let cases = [
            (
                "bad root signature",
                summrise_protocol::sign_subkey(&other_root, 3, &subkey().verifying_key(), NOW),
                0,
                NOW,
            ),
            ("revoked epoch", certificate(3, NOW), 4, NOW),
            ("epoch mismatch", certificate(2, NOW), 0, NOW),
            (
                "expired",
                certificate(3, NOW),
                0,
                NOW + summrise_protocol::MAX_SUBKEY_CERT_AGE_MS + 1,
            ),
        ];
        for (label, certificate, min_epoch, now) in cases {
            assert_eq!(
                verify_credential_chained(
                    &subkey_signed,
                    Some(&certificate),
                    NODE,
                    &root_key,
                    min_epoch,
                    now,
                ),
                Err(EnrollmentError::BadSignature),
                "{label}"
            );
        }
        // Even a credential the root itself signed is refused when a broken
        // certificate rides beside it: present means chain-checked, never ignored.
        let root_signed = envelope(&root(), 3, NOW);
        assert_eq!(
            verify_credential_chained(
                &root_signed,
                Some(&certificate(2, NOW)),
                NODE,
                &root_key,
                0,
                NOW,
            ),
            Err(EnrollmentError::BadSignature),
            "a broken certificate beside a root signature is still a refusal"
        );
    }

    #[test]
    fn the_token_file_carries_the_certificate_additively() {
        let root_signed = envelope(&root(), 3, NOW);
        let cert = certificate(3, NOW);
        let with_cert = serde_json::to_value(TokenFile {
            id: NODE,
            token: "00",
            enrollment: Some(&root_signed),
            subkey: Some(&cert),
        })
        .expect("a token file");
        assert_eq!(with_cert["subkey"], cert.to_value());
        let without = serde_json::to_value(TokenFile {
            id: NODE,
            token: "00",
            enrollment: Some(&root_signed),
            subkey: None,
        })
        .expect("a token file");
        assert!(without.get("subkey").is_none(), "absent is byte-identical");
    }
}

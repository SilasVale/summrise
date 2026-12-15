//! The console's half of the P3-2 enrollment credential.
//!
//! The credential is identity, not a grant: it binds the verified workspace, the registered node
//! id and that node's peer key, and carries the epoch floor at issue (design D5). The key that
//! signs it is the console's grant key — the same key the device pins at build time — so a device
//! can verify the triple before it writes anything. When an epoch subkey is configured it signs
//! instead, after its certificate chain-checks against that grant key (the assertion precedent);
//! the certificate travels beside the envelope and no root signature is made. Minting is pure:
//! no store is read or written here, and no audit row is added; the caller's one record still
//! owns the call.
//!
//! The `SUMMRISE_P3_CLAIMS=1` flag is the rollout gate. With it off the registration response is
//! byte-for-byte today's shape; an old device ignores the additive member with it on. The member
//! is the P3-1 envelope itself, so both the registration answer and the stored token file carry
//! `enrollment: { enrollment: {v, workspace, node, peer_key, grant_epoch, issued_at_ms}, signature }`
//! and one dual-read type serves both.

use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use summrise_protocol::enrollment::{EnrollmentEnvelope, EnrollmentError, EnrollmentV1};
use summrise_protocol::SubkeyCertificate;

use crate::assertion::{Subkey, SubkeyMint};

/// The flag that turns the new claims on. Only the literal `"1"` is on: no trimming, no case
/// folding, so no off-path spelling can change the wire.
const CLAIMS_ENV: &str = "SUMMRISE_P3_CLAIMS";

/// Whether this console emits the signed credential.
pub fn claims_enabled() -> bool {
    std::env::var(CLAIMS_ENV).ok().as_deref() == Some("1")
}

/// A signed enrollment credential plus the certificate its signature chains to, when one
/// signed. The caller attaches the certificate beside the envelope; `None` is the root
/// path and the unchanged wire.
pub struct MintedEnrollment {
    pub envelope: EnrollmentEnvelope,
    pub subkey: Option<SubkeyCertificate>,
}

/// Sign a validated `(workspace, node, peer key)` credential with the console's grant key.
///
/// All four facts come from the verified registry/stores, never from a request body: a caller can
/// prove possession of a key and spend a code, but cannot name the workspace or the epoch.
pub fn mint(
    grant_key: &SigningKey,
    workspace: &str,
    node: &str,
    peer_key: &str,
    grant_epoch: u64,
    issued_at_ms: u64,
) -> Result<EnrollmentEnvelope, EnrollmentError> {
    Ok(mint_with(
        grant_key,
        None,
        workspace,
        node,
        peer_key,
        grant_epoch,
        issued_at_ms,
    )?
    .envelope)
}

/// [`mint`], optionally signing with an epoch subkey instead of the root.
///
/// A subkey is believed only when its certificate chains to the grant key's public half
/// (`verify_chain`: root signature, floor, epoch equality against the credential's own
/// `grant_epoch`, expiry at the issue time) and only when the configured key is the one
/// the certificate names. Any failure is the fieldless [`EnrollmentError::BadSignature`]:
/// a broken subkey never silently falls back to the root.
pub fn mint_with(
    grant_key: &SigningKey,
    subkey: Option<SubkeyMint<'_>>,
    workspace: &str,
    node: &str,
    peer_key: &str,
    grant_epoch: u64,
    issued_at_ms: u64,
) -> Result<MintedEnrollment, EnrollmentError> {
    let enrollment = EnrollmentV1::new(workspace, node, peer_key, grant_epoch, issued_at_ms)?;
    let (signing, certificate) = crate::assertion::subkey_signing_key(
        grant_key,
        subkey,
        enrollment.grant_epoch,
        issued_at_ms,
    )
    .map_err(|_| EnrollmentError::BadSignature)?;
    let signature = crate::hex::encode(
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

/// Mint with the deployment's subkey when one is configured, else the root path.
///
/// The `None` arm calls [`mint`] itself, so "no subkey configured" is the exact old
/// call and not a re-derivation of it.
pub fn mint_configured(
    grant_key: &SigningKey,
    subkey: Option<&Subkey>,
    workspace: &str,
    node: &str,
    peer_key: &str,
    grant_epoch: u64,
    issued_at_ms: u64,
) -> Result<MintedEnrollment, EnrollmentError> {
    match subkey {
        Some(subkey) => mint_with(
            grant_key,
            Some(subkey.mint()),
            workspace,
            node,
            peer_key,
            grant_epoch,
            issued_at_ms,
        ),
        None => mint(
            grant_key,
            workspace,
            node,
            peer_key,
            grant_epoch,
            issued_at_ms,
        )
        .map(|envelope| MintedEnrollment {
            envelope,
            subkey: None,
        }),
    }
}

/// Mint with the configured subkey only (the hub control role holds no root seed): the chain is
/// checked against the root's public half at the enrollment's own epoch and under the subkey's
/// floor; any failure is the fieldless [`EnrollmentError::BadSignature`], never a root fallback.
pub fn mint_subkey_only(
    root: &ed25519_dalek::VerifyingKey,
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
    let signature = crate::hex::encode(
        &signing
            .sign(enrollment.canonical_message().as_bytes())
            .to_bytes(),
    );
    Ok(MintedEnrollment {
        envelope: EnrollmentEnvelope {
            enrollment,
            signature,
        },
        subkey: Some(certificate),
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

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT_SEED: [u8; 32] = [0x61; 32];
    const SUBKEY_SEED: [u8; 32] = [0x62; 32];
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

    fn configured() -> Subkey {
        Subkey {
            key: subkey(),
            certificate: certificate(3, NOW),
            min_epoch: 0,
        }
    }

    #[test]
    fn without_a_subkey_the_mint_is_the_root_path_byte_for_byte() {
        let minted =
            mint_configured(&root(), None, WORKSPACE, NODE, NODE, 3, NOW).expect("a root mint");
        assert_eq!(minted.subkey, None);
        // The exact old call, and the signature is the root's over the same bytes.
        let plain = mint(&root(), WORKSPACE, NODE, NODE, 3, NOW).expect("the old mint");
        assert_eq!(minted.envelope, plain);
        let expected = root().sign(plain.canonical_message().as_bytes());
        assert_eq!(plain.signature, crate::hex::encode(&expected.to_bytes()));
    }

    #[test]
    fn a_configured_subkey_signs_and_carries_its_certificate() {
        let minted = mint_configured(&root(), Some(&configured()), WORKSPACE, NODE, NODE, 3, NOW)
            .expect("a subkey mint");
        assert_eq!(minted.subkey, Some(certificate(3, NOW)));
        let signature_bytes = crate::hex::decode_64(&minted.envelope.signature).expect("hex");
        let signature = ed25519_dalek::Signature::from_bytes(&signature_bytes);
        let message = minted.envelope.canonical_message();
        subkey()
            .verifying_key()
            .verify_strict(message.as_bytes(), &signature)
            .expect("the subkey signed");
        assert!(
            root()
                .verifying_key()
                .verify_strict(message.as_bytes(), &signature)
                .is_err(),
            "the root did not sign this one"
        );
    }

    #[test]
    fn a_broken_subkey_is_refused_not_fallen_back_to_the_root() {
        let other_root = SigningKey::from_bytes(&[0x63; 32]);
        let other_subkey = SigningKey::from_bytes(&[0x64; 32]);
        let cases = [
            (
                "bad root signature",
                Subkey {
                    key: subkey(),
                    certificate: summrise_protocol::sign_subkey(
                        &other_root,
                        3,
                        &subkey().verifying_key(),
                        NOW,
                    ),
                    min_epoch: 0,
                },
                NOW,
            ),
            (
                "revoked epoch",
                Subkey {
                    key: subkey(),
                    certificate: certificate(3, NOW),
                    min_epoch: 4,
                },
                NOW,
            ),
            (
                "epoch mismatch",
                Subkey {
                    key: subkey(),
                    certificate: certificate(2, NOW),
                    min_epoch: 0,
                },
                NOW,
            ),
            (
                "expired",
                Subkey {
                    key: subkey(),
                    certificate: certificate(3, 0),
                    min_epoch: 0,
                },
                summrise_protocol::MAX_SUBKEY_CERT_AGE_MS + 1,
            ),
            (
                "configured key is not the certificate's",
                Subkey {
                    key: subkey(),
                    certificate: summrise_protocol::sign_subkey(
                        &root(),
                        3,
                        &other_subkey.verifying_key(),
                        NOW,
                    ),
                    min_epoch: 0,
                },
                NOW,
            ),
        ];
        for (label, configured, now) in cases {
            assert_eq!(
                mint_configured(&root(), Some(&configured), WORKSPACE, NODE, NODE, 3, now).err(),
                Some(EnrollmentError::BadSignature),
                "{label}"
            );
        }
    }
}

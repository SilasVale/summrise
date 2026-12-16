//! The entry's subkey trust (C4 ①): a route answer may be signed by an epoch subkey.
//!
//! Under the B1 custody ruling the workspace root stays with the operator holder and the
//! device control role signs with a revocable epoch subkey. The entry pins only the root
//! (`root_key`); the certificate travels with the signed answer, and this module is the one
//! place the chain is checked against that pin. The chain's semantics are the B5
//! page-subkey precedent's - root signature first, then the epoch floor (revocation), then
//! the epoch match, then expiry - and the order lives in the protocol crate
//! ([`summrise_protocol::SubkeyCertificate::verify_chain`]); this module supplies the
//! deployment facts (the pin and the floor) and nothing else.

use ed25519_dalek::VerifyingKey;
use summrise_protocol::{SubkeyCertificate, SubkeyError};

/// The deployment flag naming the lowest epoch subkey this entry still believes.
///
/// Raising it is how a compromised subkey epoch is revoked on this device without a
/// re-pin of the root - the same lever the B5 page trust carries.
pub(crate) const ENTRY_SUBKEY_MIN_EPOCH_FLAG: &str = "SUMMRISE_ENTRY_SUBKEY_MIN_EPOCH";

/// The file, under the entry's data directory, holding the pinned epoch subkey certificate.
///
/// Its content is the protocol's [`SubkeyCertificate`] JSON:
/// `{"epoch": <u64>, "public_key": "<64 lowercase hex>", "issued_at_ms": <u64>,
/// "signature": "<128 lowercase hex>"}`, the signature being the workspace root's over
/// `summrise-subkey-v1\n{epoch}\n{public_key}\n{issued_at_ms}`. The name and the one-file-per-
/// fact shape follow the B5 page-subkey precedent (`page-subkey.json` beside the page it
/// vouches for); here the directory is the entry's data directory and the certificate vouches
/// for the assertions the page's sign-in cookie carries.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const ENTRY_SUBKEY_FILE: &str = "entry-subkey.json";

/// The revocation floor as one pure decision: a decimal epoch, else 0 (nothing revoked).
///
/// A malformed deployment value revokes nothing rather than bricking the entry; the
/// signed chain still gates every route that names a subkey.
pub(crate) fn min_epoch_from(value: Option<&str>) -> u64 {
    value
        .and_then(|text| text.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

/// Read and verify the pinned certificate, answering the subkey the door may believe.
///
/// `None` when the file is absent: the root path, unchanged. A file that exists but does not
/// verify is an error, never a silent fallback to the root - an operator who pinned one asked
/// for it, and falling back would undo exactly the revocation the epoch floor exists for.
///
/// The chain is checked once here (root signature, epoch floor, expiry); the per-request pass
/// then checks the assertion's signature with the returned key and everything else it always
/// checked. The epoch match is trivial at this point by construction - the certificate is
/// verified against its own epoch - because the assertion's workspace epoch is the verifier's
/// pin check, not the subkey rotation counter.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn load_pinned(
    data: &std::path::Path,
    root: Option<VerifyingKey>,
    min_epoch: u64,
    now_ms: u64,
) -> Result<Option<VerifyingKey>, String> {
    let path = data.join(ENTRY_SUBKEY_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let root = root.ok_or_else(|| {
        format!(
            "{} is pinned but this build pins no workspace root key",
            path.display()
        )
    })?;
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|_| format!("{}: not a JSON document", path.display()))?;
    let certificate = SubkeyCertificate::from_value(&value)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    certificate
        .verify_chain(&root, min_epoch, certificate.epoch, now_ms)
        .map_err(|error| format!("{}: {error}", path.display()))
        .map(Some)
}

/// What the entry pins for a subkey chain: the workspace root key and the epoch floor.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SubkeyTrust {
    /// The root public key the device pins at build/enroll time.
    pub root_key: VerifyingKey,
    /// The lowest epoch subkey this entry accepts (revocation floor).
    pub min_epoch: u64,
}

impl SubkeyTrust {
    /// The trust this process pins: the compiled root and the process floor (the deployment flag
    /// and the persisted learned floor, whichever is higher).
    pub(crate) fn from_process(root_key: VerifyingKey) -> SubkeyTrust {
        SubkeyTrust {
            root_key,
            min_epoch: crate::node::process_min_epoch(),
        }
    }

    /// Verify one certificate for a document naming `signed_epoch`, returning the subkey
    /// the document's signature may then be checked against.
    pub(crate) fn verify(
        &self,
        certificate: &SubkeyCertificate,
        signed_epoch: u64,
        now_ms: u64,
    ) -> Result<VerifyingKey, SubkeyError> {
        certificate.verify_chain(&self.root_key, self.min_epoch, signed_epoch, now_ms)
    }

    /// The key one signed document's signature is checked with.
    ///
    /// No certificate is the ordinary path: the root itself, exactly as before. A certificate
    /// is believed only after the chain verifies for the document's own `signed_epoch`, and
    /// then it is its subkey - never both, never the certificate's say-so alone. Every door
    /// that verifies a root- or subkey-signed document shares this one decision instead of
    /// copying an assertion-named one.
    pub(crate) fn document_key(
        &self,
        certificate: Option<&SubkeyCertificate>,
        signed_epoch: u64,
        now_ms: u64,
    ) -> Result<VerifyingKey, SubkeyError> {
        match certificate {
            // M4b root-acceptance arm: a document carrying no certificate is root-signed and
            // verifies under the root anchor. M4b retires this arm (a certificate becomes
            // required); M4a keeps it and adds no other root-accept path.
            None => Ok(self.root_key),
            Some(certificate) => self.verify(certificate, signed_epoch, now_ms),
        }
    }

    /// A compatibility spelling of [`Self::document_key`] for callers not yet converged.
    ///
    /// No certificate is the ordinary path: the root itself, exactly as before. A certificate
    /// is believed only after the chain verifies, and then it is its subkey - never both, never
    /// the certificate's say-so alone. New callers use `document_key`; this name remains until
    /// its last call sites move.
    pub(crate) fn assertion_key(
        &self,
        certificate: Option<&SubkeyCertificate>,
        signed_epoch: u64,
        now_ms: u64,
    ) -> Result<VerifyingKey, SubkeyError> {
        self.document_key(certificate, signed_epoch, now_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;

    const ROOT_SEED: [u8; 32] = [0x51; 32];
    const SUBKEY_SEED: [u8; 32] = [0x52; 32];
    const NOW: u64 = 1_700_000_000_000;

    fn trust(min_epoch: u64) -> SubkeyTrust {
        SubkeyTrust {
            root_key: SigningKey::from_bytes(&ROOT_SEED).verifying_key(),
            min_epoch,
        }
    }

    fn certificate(epoch: u64, issued_at_ms: u64) -> SubkeyCertificate {
        summrise_protocol::sign_subkey(
            &SigningKey::from_bytes(&ROOT_SEED),
            epoch,
            &SigningKey::from_bytes(&SUBKEY_SEED).verifying_key(),
            issued_at_ms,
        )
    }

    #[test]
    fn the_floor_is_a_decimal_epoch_and_a_bad_value_revokes_nothing() {
        assert_eq!(min_epoch_from(Some("7")), 7);
        assert_eq!(min_epoch_from(Some(" 7 ")), 7);
        assert_eq!(min_epoch_from(Some("")), 0);
        assert_eq!(min_epoch_from(Some("seven")), 0);
        assert_eq!(min_epoch_from(None), 0);
    }

    #[test]
    fn a_verified_certificate_yields_its_subkey() {
        let key = trust(2)
            .verify(&certificate(3, NOW), 3, NOW)
            .expect("the chain verifies");
        assert_eq!(key, SigningKey::from_bytes(&SUBKEY_SEED).verifying_key());
    }

    #[test]
    fn the_floor_is_the_entrys_and_refuses_an_older_epoch() {
        assert_eq!(
            trust(4).verify(&certificate(3, NOW), 3, NOW),
            Err(SubkeyError::RevokedEpoch {
                epoch: 3,
                min_epoch: 4
            })
        );
    }

    #[test]
    fn the_entry_subkey_trust_reads_the_process_floor() {
        let _guard = crate::node::process_floor_for_test(9);
        let trust = SubkeyTrust::from_process(SigningKey::from_bytes(&ROOT_SEED).verifying_key());
        assert_eq!(
            trust.min_epoch, 9,
            "the entry trust reads the process floor, not only the deployment env"
        );
        assert_eq!(
            trust.verify(&certificate(8, NOW), 8, NOW),
            Err(SubkeyError::RevokedEpoch {
                epoch: 8,
                min_epoch: 9
            }),
            "an epoch below the process floor is revoked"
        );
    }

    #[test]
    fn no_certificate_is_the_root_path_and_a_verified_one_is_its_subkey() {
        let subkey = SigningKey::from_bytes(&SUBKEY_SEED).verifying_key();
        assert_eq!(
            trust(0).assertion_key(None, 3, NOW),
            Ok(SigningKey::from_bytes(&ROOT_SEED).verifying_key())
        );
        assert_eq!(
            trust(0).assertion_key(Some(&certificate(3, NOW)), 3, NOW),
            Ok(subkey)
        );
    }

    #[test]
    fn document_key_is_the_canonical_decision_and_the_compat_spelling_delegates() {
        let root = SigningKey::from_bytes(&ROOT_SEED).verifying_key();
        let subkey = SigningKey::from_bytes(&SUBKEY_SEED).verifying_key();
        let good = certificate(3, NOW);
        let foreign =
            summrise_protocol::sign_subkey(&SigningKey::from_bytes(&[0x53; 32]), 3, &subkey, NOW);
        let cases = [
            ("no certificate: the root path", None, 3, NOW, Some(root)),
            (
                "chained certificate: the subkey",
                Some(&good),
                3,
                NOW,
                Some(subkey),
            ),
            (
                "another root's certificate: refused",
                Some(&foreign),
                3,
                NOW,
                None,
            ),
            (
                "expired certificate: refused",
                Some(&good),
                3,
                NOW + summrise_protocol::MAX_SUBKEY_CERT_AGE_MS + 1,
                None,
            ),
        ];
        for (label, certificate, signed_epoch, now_ms, expected) in cases {
            let canonical = trust(0).document_key(certificate, signed_epoch, now_ms);
            let legacy = trust(0).assertion_key(certificate, signed_epoch, now_ms);
            assert_eq!(
                legacy, canonical,
                "{label}: the old assertion_key spelling delegates to document_key"
            );
            assert_eq!(
                canonical.ok(),
                expected,
                "{label}: document_key is the canonical decision"
            );
        }
    }

    #[test]
    fn the_assertion_chain_rejected_matrix_is_the_protocols() {
        let good = certificate(3, NOW);
        let other_root = SigningKey::from_bytes(&[0x53; 32]);
        let cases = [
            (
                "bad root signature",
                summrise_protocol::sign_subkey(
                    &other_root,
                    3,
                    &SigningKey::from_bytes(&SUBKEY_SEED).verifying_key(),
                    NOW,
                ),
                trust(0),
                3,
                NOW,
            ),
            ("revoked epoch", good.clone(), trust(4), 3, NOW),
            ("epoch mismatch", good.clone(), trust(0), 2, NOW),
            (
                "expired",
                certificate(3, NOW),
                trust(0),
                3,
                NOW + summrise_protocol::MAX_SUBKEY_CERT_AGE_MS + 1,
            ),
        ];
        for (label, certificate, trust, signed_epoch, now_ms) in cases {
            assert!(
                trust
                    .assertion_key(Some(&certificate), signed_epoch, now_ms)
                    .is_err(),
                "{label}"
            );
        }
    }

    #[test]
    fn the_pinned_certificate_file_is_optional_verified_and_never_a_fallback() {
        let dir = std::env::temp_dir().join(format!(
            "summrise-entry-subkey-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let root = SigningKey::from_bytes(&ROOT_SEED);
        let subkey = SigningKey::from_bytes(&SUBKEY_SEED).verifying_key();

        // Absent file: the root path, no error.
        assert_eq!(
            load_pinned(&dir, Some(root.verifying_key()), 0, NOW),
            Ok(None)
        );
        // A good certificate pins its subkey.
        let certificate = certificate(3, NOW);
        std::fs::write(
            dir.join(ENTRY_SUBKEY_FILE),
            serde_json::to_vec(&certificate).unwrap(),
        )
        .unwrap();
        assert_eq!(
            load_pinned(&dir, Some(root.verifying_key()), 0, NOW),
            Ok(Some(subkey))
        );
        // Below the floor, expired, another root, or no pinned root: each is an error.
        assert!(load_pinned(&dir, Some(root.verifying_key()), 4, NOW).is_err());
        assert!(load_pinned(
            &dir,
            Some(root.verifying_key()),
            0,
            NOW + summrise_protocol::MAX_SUBKEY_CERT_AGE_MS + 1
        )
        .is_err());
        let other_root = SigningKey::from_bytes(&[0x53; 32]);
        assert!(load_pinned(&dir, Some(other_root.verifying_key()), 0, NOW).is_err());
        assert!(load_pinned(&dir, None, 0, NOW).is_err());
        // A file that is not a certificate is an error too, never a silent root.
        std::fs::write(dir.join(ENTRY_SUBKEY_FILE), b"not json").unwrap();
        assert!(load_pinned(&dir, Some(root.verifying_key()), 0, NOW).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }
}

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

/// The revocation floor as one pure decision: a decimal epoch, else 0 (nothing revoked).
///
/// A malformed deployment value revokes nothing rather than bricking the entry; the
/// signed chain still gates every route that names a subkey.
pub(crate) fn min_epoch_from(value: Option<&str>) -> u64 {
    value
        .and_then(|text| text.trim().parse::<u64>().ok())
        .unwrap_or(0)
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
    /// The trust this process pins: the compiled root and the deployment floor.
    pub(crate) fn from_process(root_key: VerifyingKey) -> SubkeyTrust {
        SubkeyTrust {
            root_key,
            min_epoch: min_epoch_from(std::env::var(ENTRY_SUBKEY_MIN_EPOCH_FLAG).ok().as_deref()),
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
}

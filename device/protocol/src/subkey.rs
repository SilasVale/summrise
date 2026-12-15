//! Subkey certificate v1: the root-signed statement that one epoch's subkey may sign.
//!
//! Under the B1 custody ruling the workspace root stays with the operator holder and a
//! device control role signs with a revocable epoch subkey. The certificate is how a
//! verifier that pins only the root learns the subkey: the root signs
//! `(epoch, subkey public key, issued_at_ms)`, and everything signed by the subkey names
//! the same epoch. Revocation is the epoch floor: raising the minimum accepted epoch
//! refuses every older subkey however valid its signature, so a compromised subkey is
//! retired without a re-pin.
//!
//! The shape follows the B5 page-subkey precedent (`page-subkey.json`,
//! `summrise-console-page`'s manifest): the same root-signs-an-epoch-subkey semantics,
//! the same epoch-floor revocation, and the same rule that the signed document's epoch
//! must equal the certificate's. It adds `issued_at_ms`, so a certificate is also bounded
//! in time ([`MAX_SUBKEY_CERT_AGE_MS`]) and an old one cannot be replayed forever.
//!
//! This is the one wire type in this crate that verifies a signature itself: the chain is
//! the certificate's meaning, and the verification is pure computation (no socket, no
//! file, no clock), so it still belongs to a crate that only decides values.

use std::fmt;

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Deserializer, Serialize};

/// The longest a certificate is believed after it was issued. A subkey signs short-lived
/// facts (route grants live at most [`crate::MAX_ROUTE_TTL_MS`]); a week matches the
/// longest credential lifetime the control role mints, and rotation via the epoch floor
/// is the real revocation lever, expiry only the backstop.
pub const MAX_SUBKEY_CERT_AGE_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// Why a subkey certificate was refused. The set is closed; the epoch variants carry only
/// the two numbers the caller already sent, never an id, key or workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubkeyError {
    /// A member is missing, mistyped, out of bounds, or not lowercase hex of its length.
    Malformed,
    /// The root signature over the certificate's canonical message did not verify.
    BadSignature,
    /// The certificate's epoch is below the verifier's floor: that subkey is revoked.
    RevokedEpoch {
        /// The epoch the certificate names.
        epoch: u64,
        /// The lowest epoch the verifier still accepts.
        min_epoch: u64,
    },
    /// The document the subkey signed names a different epoch than the certificate.
    EpochMismatch {
        /// The epoch in the signed document.
        signed_epoch: u64,
        /// The epoch in the certificate.
        certificate_epoch: u64,
    },
    /// The certificate is older than [`MAX_SUBKEY_CERT_AGE_MS`].
    Expired,
    /// The configured signing key is not the public key the certificate names: the mint
    /// would sign with a key no verifier can chain to this certificate.
    KeyMismatch,
}

impl fmt::Display for SubkeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SubkeyError::Malformed => f.write_str("malformed subkey certificate"),
            SubkeyError::BadSignature => f.write_str("subkey certificate signature invalid"),
            SubkeyError::RevokedEpoch { epoch, min_epoch } => {
                write!(f, "subkey epoch {epoch} is revoked (floor {min_epoch})")
            }
            SubkeyError::EpochMismatch {
                signed_epoch,
                certificate_epoch,
            } => write!(
                f,
                "signed epoch {signed_epoch} != subkey epoch {certificate_epoch}"
            ),
            SubkeyError::Expired => f.write_str("subkey certificate expired"),
            SubkeyError::KeyMismatch => f.write_str("subkey key does not match its certificate"),
        }
    }
}

impl std::error::Error for SubkeyError {}

/// Exactly `chars` ASCII characters from `[0-9a-f]`. Uppercase and short forms are both refused.
fn is_lower_hex(value: &str, chars: usize) -> bool {
    value.len() == chars
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn hex_decode<const N: usize>(text: &str) -> Option<[u8; N]> {
    if !is_lower_hex(text, N * 2) {
        return None;
    }
    let mut out = [0u8; N];
    for (index, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// The root-signed statement that `epoch`'s subkey may sign.
///
/// JSON: `{"epoch": <u64>, "public_key": "<64 hex>", "issued_at_ms": <u64>,
/// "signature": "<128 hex>"}`. The signature is the root key's Ed25519 signature over
/// [`SubkeyCertificate::canonical_message`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SubkeyCertificate {
    /// The epoch this subkey belongs to; every document it signs names the same epoch.
    pub epoch: u64,
    /// The subkey's Ed25519 public key, 64 lowercase hex.
    pub public_key: String,
    /// When the root issued this certificate, Unix milliseconds.
    pub issued_at_ms: u64,
    /// The root's Ed25519 signature, 128 lowercase hex.
    pub signature: String,
}

impl SubkeyCertificate {
    /// Read a certificate, re-applying every shape rule. A wire value cannot smuggle a
    /// short key, uppercase hex or a mistyped epoch past the type.
    pub fn from_value(value: &serde_json::Value) -> Result<SubkeyCertificate, SubkeyError> {
        let object = value.as_object().ok_or(SubkeyError::Malformed)?;
        let epoch = match object.get("epoch") {
            Some(serde_json::Value::Number(number)) => {
                number.as_u64().ok_or(SubkeyError::Malformed)?
            }
            _ => return Err(SubkeyError::Malformed),
        };
        let issued_at_ms = match object.get("issued_at_ms") {
            Some(serde_json::Value::Number(number)) => {
                number.as_u64().ok_or(SubkeyError::Malformed)?
            }
            _ => return Err(SubkeyError::Malformed),
        };
        let public_key = match object.get("public_key") {
            Some(serde_json::Value::String(text)) if is_lower_hex(text, 64) => text.clone(),
            _ => return Err(SubkeyError::Malformed),
        };
        let signature = match object.get("signature") {
            Some(serde_json::Value::String(text)) if is_lower_hex(text, 128) => text.clone(),
            _ => return Err(SubkeyError::Malformed),
        };
        Ok(SubkeyCertificate {
            epoch,
            public_key,
            issued_at_ms,
            signature,
        })
    }

    /// This certificate as the JSON value the wire carries.
    pub fn to_value(&self) -> serde_json::Value {
        serde_json::to_value(self).expect("a wire shape")
    }

    /// The exact bytes the root signs: one domain line, then the epoch, the key and the
    /// issue time, one per line. The domain line is the version - a signature over this
    /// message can never be read as one over another document.
    pub fn canonical_message(&self) -> String {
        format!(
            "summrise-subkey-v1\n{}\n{}\n{}",
            self.epoch, self.public_key, self.issued_at_ms
        )
    }

    /// The subkey this certificate names, as a key.
    pub fn public_key(&self) -> Result<VerifyingKey, SubkeyError> {
        let bytes = hex_decode::<32>(&self.public_key).ok_or(SubkeyError::Malformed)?;
        VerifyingKey::from_bytes(&bytes).map_err(|_| SubkeyError::Malformed)
    }

    /// Whether the root really signed this certificate's canonical message.
    pub fn verify_root_signature(&self, root: &VerifyingKey) -> Result<(), SubkeyError> {
        let bytes = hex_decode::<64>(&self.signature).ok_or(SubkeyError::Malformed)?;
        let signature = Signature::from_bytes(&bytes);
        root.verify_strict(self.canonical_message().as_bytes(), &signature)
            .map_err(|_| SubkeyError::BadSignature)
    }

    /// Verify the whole chain and return the subkey a document may then be checked against.
    ///
    /// Order is load-bearing, the B5 precedent's: root signature first (nothing an
    /// unsigned certificate says is believed), then the revocation floor, then the
    /// epoch match, then expiry. `signed_epoch` is the epoch named by the document the
    /// subkey signed; `min_epoch` is the verifier's floor; `now_ms` its clock.
    pub fn verify_chain(
        &self,
        root: &VerifyingKey,
        min_epoch: u64,
        signed_epoch: u64,
        now_ms: u64,
    ) -> Result<VerifyingKey, SubkeyError> {
        self.verify_root_signature(root)?;
        if self.epoch < min_epoch {
            return Err(SubkeyError::RevokedEpoch {
                epoch: self.epoch,
                min_epoch,
            });
        }
        if signed_epoch != self.epoch {
            return Err(SubkeyError::EpochMismatch {
                signed_epoch,
                certificate_epoch: self.epoch,
            });
        }
        if now_ms > self.issued_at_ms.saturating_add(MAX_SUBKEY_CERT_AGE_MS) {
            return Err(SubkeyError::Expired);
        }
        self.public_key()
    }
}

impl<'de> Deserialize<'de> for SubkeyCertificate {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        SubkeyCertificate::from_value(&value).map_err(serde::de::Error::custom)
    }
}

/// Sign one epoch's subkey with the root (producer side; the control role and tests share
/// this one spelling).
pub fn sign_subkey(
    root: &SigningKey,
    epoch: u64,
    subkey: &VerifyingKey,
    issued_at_ms: u64,
) -> SubkeyCertificate {
    let certificate = SubkeyCertificate {
        epoch,
        public_key: hex_encode(subkey.as_bytes()),
        issued_at_ms,
        signature: String::new(),
    };
    let signature = root.sign(certificate.canonical_message().as_bytes());
    SubkeyCertificate {
        signature: hex_encode(&signature.to_bytes()),
        ..certificate
    }
}

/// The epoch subkey one mint signs with: the key, the root-signed certificate that chains
/// it to the root, and the revocation floor the chain is checked against.
pub struct SubkeyMint<'a> {
    /// The signing key the certificate names.
    pub key: &'a SigningKey,
    /// The root-signed certificate for `key`.
    pub certificate: &'a SubkeyCertificate,
    /// The lowest epoch still believed.
    pub min_epoch: u64,
}

/// A configured epoch subkey: the signing key, its root-signed certificate and the floor.
///
/// Owned because it lives for the process in the minter's state; [`SubkeyMint`] is the
/// per-mint borrow of it.
#[derive(Clone)]
pub struct Subkey {
    /// The signing key the certificate names.
    pub key: SigningKey,
    /// The root-signed certificate for `key`.
    pub certificate: SubkeyCertificate,
    /// The lowest epoch still believed.
    pub min_epoch: u64,
}

impl Subkey {
    /// The mint view of this subkey.
    pub fn mint(&self) -> SubkeyMint<'_> {
        SubkeyMint {
            key: &self.key,
            certificate: &self.certificate,
            min_epoch: self.min_epoch,
        }
    }
}

/// The key one mint signs with, and the certificate to carry beside the document.
///
/// The one mint-side chain check every duty reuses: the subkey is believed only when its
/// certificate chains to `root` (the workspace root's public half — the anchor this crate's
/// verifiers pin, so a minter holding no root seed can still check) at the document's own
/// `signed_epoch` and not below the configured floor, and only when the configured key is
/// the one the certificate names ([`SubkeyError::KeyMismatch`]). Any failure is the
/// caller's refusal to map onto its own closed code: a broken subkey never silently falls
/// back to the root, and this function cannot fall back either — it holds no root key, only
/// its public half. The console's root path (`None` subkey) stays the console wrapper's
/// arm, exactly as it was before the sink.
pub fn subkey_signing_key<'a>(
    root: &VerifyingKey,
    subkey: SubkeyMint<'a>,
    signed_epoch: u64,
    now_ms: u64,
) -> Result<(&'a SigningKey, SubkeyCertificate), SubkeyError> {
    let chained = subkey
        .certificate
        .verify_chain(root, subkey.min_epoch, signed_epoch, now_ms)?;
    if chained != subkey.key.verifying_key() {
        return Err(SubkeyError::KeyMismatch);
    }
    Ok((subkey.key, subkey.certificate.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT_SEED: [u8; 32] = [0x51; 32];
    const SUBKEY_SEED: [u8; 32] = [0x52; 32];
    const NOW: u64 = 1_700_000_000_000;

    fn root() -> SigningKey {
        SigningKey::from_bytes(&ROOT_SEED)
    }

    fn subkey() -> SigningKey {
        SigningKey::from_bytes(&SUBKEY_SEED)
    }

    fn certificate() -> SubkeyCertificate {
        sign_subkey(&root(), 3, &subkey().verifying_key(), NOW)
    }

    #[test]
    fn a_good_chain_returns_the_subkey() {
        let cert = certificate();
        let key = cert
            .verify_chain(&root().verifying_key(), 3, 3, NOW)
            .expect("the chain verifies");
        assert_eq!(key, subkey().verifying_key());
        // A subkey-signed document verifies under the key the chain returned.
        use ed25519_dalek::Verifier as _;
        let signature = {
            use ed25519_dalek::Signer as _;
            subkey().sign(b"a signed route")
        };
        assert!(key.verify(b"a signed route", &signature).is_ok());
    }

    #[test]
    fn a_bad_root_signature_is_refused() {
        let mut cert = certificate();
        cert.signature = "00".repeat(64);
        assert_eq!(
            cert.verify_chain(&root().verifying_key(), 0, 3, NOW),
            Err(SubkeyError::BadSignature)
        );
        // Another root's signature is just as bad as garbage.
        let other_root = SigningKey::from_bytes(&[0x53; 32]).verifying_key();
        assert_eq!(
            certificate().verify_chain(&other_root, 0, 3, NOW),
            Err(SubkeyError::BadSignature)
        );
    }

    #[test]
    fn an_epoch_below_the_floor_is_revoked() {
        assert_eq!(
            certificate().verify_chain(&root().verifying_key(), 4, 3, NOW),
            Err(SubkeyError::RevokedEpoch {
                epoch: 3,
                min_epoch: 4
            })
        );
    }

    #[test]
    fn a_signed_epoch_that_does_not_match_is_refused() {
        assert_eq!(
            certificate().verify_chain(&root().verifying_key(), 0, 2, NOW),
            Err(SubkeyError::EpochMismatch {
                signed_epoch: 2,
                certificate_epoch: 3
            })
        );
    }

    #[test]
    fn an_expired_certificate_is_refused() {
        let expired = NOW + MAX_SUBKEY_CERT_AGE_MS + 1;
        assert_eq!(
            certificate().verify_chain(&root().verifying_key(), 0, 3, expired),
            Err(SubkeyError::Expired)
        );
        // Exactly at the bound is still believed: expiry is `>` the age, not `>=`.
        assert!(certificate()
            .verify_chain(&root().verifying_key(), 0, 3, NOW + MAX_SUBKEY_CERT_AGE_MS)
            .is_ok());
    }

    #[test]
    fn a_malformed_certificate_is_refused_member_by_member() {
        let good = certificate().to_value();
        let cases = [
            serde_json::json!({}),
            serde_json::json!({ "epoch": 3, "public_key": good["public_key"], "issued_at_ms": NOW }),
            serde_json::json!({ "epoch": -1, "public_key": good["public_key"], "issued_at_ms": NOW, "signature": good["signature"] }),
            serde_json::json!({ "epoch": 3, "public_key": good["public_key"].as_str().unwrap().to_uppercase(), "issued_at_ms": NOW, "signature": good["signature"] }),
            serde_json::json!({ "epoch": 3, "public_key": &good["public_key"].as_str().unwrap()[..62], "issued_at_ms": NOW, "signature": good["signature"] }),
            serde_json::json!({ "epoch": 3, "public_key": good["public_key"], "issued_at_ms": "now", "signature": good["signature"] }),
            serde_json::json!({ "epoch": 3, "public_key": good["public_key"], "issued_at_ms": NOW, "signature": "00" }),
        ];
        for case in cases {
            assert_eq!(
                SubkeyCertificate::from_value(&case),
                Err(SubkeyError::Malformed),
                "{case}"
            );
        }
    }

    #[test]
    fn the_json_roundtrip_is_the_same_certificate() {
        let cert = certificate();
        let text = serde_json::to_string(&cert).expect("serializes");
        let read: SubkeyCertificate = serde_json::from_str(&text).expect("reads back");
        assert_eq!(read, cert);
        assert_eq!(SubkeyCertificate::from_value(&cert.to_value()), Ok(cert));
    }

    #[test]
    fn the_mint_helper_returns_the_chained_subkey_and_its_certificate() {
        let cert = certificate();
        let key = subkey();
        let mint = SubkeyMint {
            key: &key,
            certificate: &cert,
            min_epoch: 3,
        };
        let (signing, carried) =
            subkey_signing_key(&root().verifying_key(), mint, 3, NOW).expect("the chain verifies");
        assert_eq!(signing.verifying_key(), key.verifying_key());
        assert_eq!(carried, cert);
    }

    #[test]
    fn the_mint_helper_refuses_every_broken_chain_without_a_fallback() {
        let cert = certificate();
        let key = subkey();
        fn mint<'a>(
            key: &'a SigningKey,
            certificate: &'a SubkeyCertificate,
            min_epoch: u64,
        ) -> SubkeyMint<'a> {
            SubkeyMint {
                key,
                certificate,
                min_epoch,
            }
        }
        // A certificate another root signed: the chain is refused, never the root tried instead.
        let foreign = sign_subkey(
            &SigningKey::from_bytes(&[0x53; 32]),
            3,
            &key.verifying_key(),
            NOW,
        );
        assert_eq!(
            subkey_signing_key(&root().verifying_key(), mint(&key, &foreign, 3), 3, NOW),
            Err(SubkeyError::BadSignature)
        );
        // The floor revokes this epoch.
        assert_eq!(
            subkey_signing_key(&root().verifying_key(), mint(&key, &cert, 4), 3, NOW),
            Err(SubkeyError::RevokedEpoch {
                epoch: 3,
                min_epoch: 4
            })
        );
        // The document names another epoch than the certificate.
        assert_eq!(
            subkey_signing_key(&root().verifying_key(), mint(&key, &cert, 3), 2, NOW),
            Err(SubkeyError::EpochMismatch {
                signed_epoch: 2,
                certificate_epoch: 3
            })
        );
        // The certificate is expired at the mint instant.
        assert_eq!(
            subkey_signing_key(
                &root().verifying_key(),
                mint(&key, &cert, 3),
                3,
                NOW + MAX_SUBKEY_CERT_AGE_MS + 1
            ),
            Err(SubkeyError::Expired)
        );
        // The configured key is not the one the certificate names.
        let other = SigningKey::from_bytes(&[0x54; 32]);
        assert_eq!(
            subkey_signing_key(&root().verifying_key(), mint(&other, &cert, 3), 3, NOW),
            Err(SubkeyError::KeyMismatch)
        );
        // The owned form hands out the same borrow.
        let owned = Subkey {
            key: subkey(),
            certificate: certificate(),
            min_epoch: 3,
        };
        let (signing, _) = subkey_signing_key(&root().verifying_key(), owned.mint(), 3, NOW)
            .expect("the owned subkey chains");
        assert_eq!(signing.verifying_key(), owned.key.verifying_key());
    }

    #[test]
    fn the_canonical_message_names_its_domain_and_every_signed_field() {
        let cert = certificate();
        assert_eq!(
            cert.canonical_message(),
            format!(
                "summrise-subkey-v1\n3\n{}\n{NOW}",
                hex_encode(subkey().verifying_key().as_bytes())
            )
        );
        // A different epoch, key or issue time is a different message: no field is unsigned.
        let mut other = cert.clone();
        other.issued_at_ms += 1;
        assert_ne!(other.canonical_message(), cert.canonical_message());
        other = cert.clone();
        other.epoch += 1;
        assert_ne!(other.canonical_message(), cert.canonical_message());
    }
}

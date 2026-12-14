//! Test fixtures for a release: one fixed signing key and the manifests it signs.
//!
//! `--stage`'s tests need the same fixtures as the stager's, and a second hand-rolled signer would
//! be a second spelling of the signed message - exactly the thing this module exists to keep
//! single. It is `#[cfg(test)]` at its declaration in the parent.

use super::{hex_encode, sha256_hex, Manifest};
use ed25519_dalek::{Signer, SigningKey};

/// A fixed seed stands in for the release signing key.
pub(crate) const TEST_SEED: [u8; 32] = [7u8; 32];

/// The test signing key.
pub(crate) fn signing_key() -> SigningKey {
    SigningKey::from_bytes(&TEST_SEED)
}

/// A manifest signed over exactly the message the stager verifies.
pub(crate) fn manifest_for(
    version: &str,
    channel: &str,
    bytes: &[u8],
    key: &SigningKey,
    min_version: &str,
) -> Manifest {
    let sha256 = sha256_hex(bytes);
    let message = format!("{version}\n{channel}\n{sha256}");
    let signature = key.sign(message.as_bytes());
    Manifest {
        version: version.to_owned(),
        channel: channel.to_owned(),
        sha256,
        signature: hex_encode(&signature.to_bytes()),
        min_version: min_version.to_owned(),
    }
}

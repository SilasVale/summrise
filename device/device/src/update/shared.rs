//! The helpers the update family shares: signature verification, atomic writes, digests
//! and hex, and the clock. Each lives here exactly once — a second spelling of any of
//! them would be a second version of the security property.

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};
use summrise_core::manifest::Manifest;

use super::staging::StageError;

/// Millisecond Unix time, saturating at the epoch for a clock before it.
pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

/// Verify the manifest's signature over exactly `"{version}\n{channel}\n{sha256}"`.
pub(super) fn verify_manifest_signature(
    manifest: &Manifest,
    pubkey: &VerifyingKey,
) -> Result<(), StageError> {
    let bytes = hex_decode(&manifest.signature)
        .filter(|bytes| bytes.len() == 64)
        .ok_or(StageError::Signature)?;
    let signature = Signature::from_slice(&bytes).map_err(|_| StageError::Signature)?;
    let message = format!(
        "{}\n{}\n{}",
        manifest.version, manifest.channel, manifest.sha256
    );
    pubkey
        .verify_strict(message.as_bytes(), &signature)
        .map_err(|_| StageError::Signature)
}

/// Write `bytes` to `path` through a random sibling, fsynced and renamed.
///
/// The rename is the commit point. A write that fails before it leaves the old file in place and
/// removes the temporary one; a write that fails after it has already produced the new file. The
/// temporary is created with `create_new` under an unpredictable name (NEW-8), so a planted
/// `<name>.tmp` link cannot receive the bytes.
pub(super) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let (temporary, mut file) = crate::fsutil::create_new_sibling(path)?;
    let result = (|| -> io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    })();

    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Lower-hex SHA-256 of `bytes`.
pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex_encode(&hasher.finalize())
}

/// Decode a hex string; `None` for an odd length, non-ASCII or a non-hex character.
pub(super) fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.is_ascii() {
        return None;
    }
    let mut bytes = Vec::with_capacity(text.len() / 2);
    for pair in text.as_bytes().as_chunks::<2>().0 {
        let high = (pair[0] as char).to_digit(16)?;
        let low = (pair[1] as char).to_digit(16)?;
        bytes.push((high * 16 + low) as u8);
    }
    Some(bytes)
}

/// Lower-hex encoding, used for digests and signatures in the sidecar.
pub(super) fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        // Writing to a String cannot fail.
        let _ = write!(text, "{byte:02x}");
    }
    text
}

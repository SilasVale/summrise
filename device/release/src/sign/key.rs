//! The signing key material: the key file, the seed, and the hex and digest helpers.
//!
//! Split out of `sign` as a pure move; the parent re-exports the items so
//! `release::sign::{...}` keep their paths.

use super::*;

/// The only mode a key file may have on a platform that exposes Unix modes.
pub const KEY_FILE_MODE: u32 = 0o600;

/// Read the signing key from a key file, checking its mode before its contents.
pub fn read_seed(path: &Path) -> Result<SigningKey, SignError> {
    let metadata = fs::metadata(path).map_err(|source| SignError::KeyFile {
        path: path.to_owned(),
        source,
    })?;
    if let Some(mode) = unix_mode(&metadata) {
        if mode != KEY_FILE_MODE {
            return Err(SignError::KeyPermissions {
                path: path.to_owned(),
                mode,
            });
        }
    }

    let text = fs::read_to_string(path).map_err(|source| SignError::KeyFile {
        path: path.to_owned(),
        source,
    })?;
    seed_from_hex(text.trim())
}

/// Parse a 32-byte ed25519 seed from 64 hex characters.
pub fn seed_from_hex(text: &str) -> Result<SigningKey, SignError> {
    let bytes = hex_decode(text).ok_or(SignError::Seed)?;
    let seed: [u8; 32] = bytes.try_into().map_err(|_| SignError::Seed)?;
    Ok(SigningKey::from_bytes(&seed))
}

/// Lower-hex SHA-256 of the artifact.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex_encode(&hasher.finalize())
}

/// Lower-hex encoding, used for the digest and the signature in the document.
pub fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        // Writing to a String cannot fail.
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// Decode a hex string; `None` for an odd length, non-ASCII or a non-hex character.
pub(crate) fn hex_decode(text: &str) -> Option<Vec<u8>> {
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

/// Generate a fresh 32-byte seed at `path` and return its public key.
///
/// A key that must never appear in a command line or a log has to be generated where it will live.
/// The file is created exclusively (no overwrite), 0600 on Unix, and only the public half is
/// printed — the same discipline as [`read_seed`], in reverse.
pub fn generate_seed(path: &Path) -> Result<String, SignError> {
    use rand_core::RngCore as _;
    use std::io::Write as _;
    let mut bytes = [0u8; 32];
    rand_core::OsRng.fill_bytes(&mut bytes);
    let text = hex_encode(&bytes);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|source| SignError::KeyFile {
        path: path.to_owned(),
        source,
    })?;
    file.write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|source| SignError::KeyFile {
            path: path.to_owned(),
            source,
        })?;
    let key = SigningKey::from_bytes(&bytes);
    Ok(hex_encode(key.verifying_key().as_bytes()))
}

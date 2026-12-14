//! Signing a release document with the offline release key.
//!
//! The key is a **file** holding the 32-byte ed25519 seed as hex, and its Unix mode must be
//! `0600`. The seed is never an argument, never printed and never put in an error: the process
//! table and the shell history are not secret stores. On Windows `std` exposes no Unix mode, so
//! [`read_seed`] refuses only when a mode is readable and wrong; the file's ACL is the platform's
//! protection there.
//!
//! The document is written through a random sibling, fsynced and renamed into place, so a reader
//! sees an old document or a complete new one, never a half-written file.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};

use crate::document::{
    artifact_message, canonical_message, version_is_plain, Channel, ReleaseDocument, VersionField,
};
use crate::url::{parse_release_url_allowing_plaintext, UrlError};

/// The permission bits of `metadata` where the platform exposes a Unix mode.
#[cfg(unix)]
fn unix_mode(metadata: &fs::Metadata) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;

    Some(metadata.permissions().mode() & 0o777)
}

/// Windows exposes no Unix mode through `std`; its ACL is the protection that matters there.
#[cfg(not(unix))]
fn unix_mode(_metadata: &fs::Metadata) -> Option<u32> {
    None
}

/// Create a brand-new temporary sibling of `path` with an unpredictable name.
fn create_new_sibling(path: &Path) -> io::Result<(PathBuf, File)> {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};

    let name = path
        .file_name()
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} has no file name", path.display()),
            )
        })?
        .to_string_lossy()
        .into_owned();
    for _ in 0..16 {
        // `RandomState` is seeded from OS entropy, so the nonce is not derivable from the clock or
        // the pid; `create_new` makes even a guessed name fail rather than follow a planted link.
        let nonce = RandomState::new().build_hasher().finish();
        let temporary = path.with_file_name(format!(".{name}.{nonce:016x}.tmp"));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => return Ok((temporary, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!(
            "cannot create a temporary file beside {} after 16 attempts",
            path.display()
        ),
    ))
}

/// Write `bytes` to `path` through a random sibling, fsynced and renamed.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let (temporary, mut file) = create_new_sibling(path)?;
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

/// The first-generation sidecar the launcher verifies before it seeds `baseline/current`.
///
/// The message is the older one the launcher already checks — `"{version}\n{channel}\n{sha256}"` —
/// and it is signed by the **launcher** key, not the release key: the first generation is the root
/// of trust, and an update key must not be able to mint one. This is the same shape the app writes
/// for a staged update, which is why the launcher has one verdict for both.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactSidecar {
    /// The release version, e.g. `0.1.1`.
    pub version: String,
    /// The channel the signature was made for.
    pub channel: Channel,
    /// Lower-hex SHA-256 of the binary.
    pub sha256: String,
    /// Lower-hex ed25519 signature over `"{version}\n{channel}\n{sha256}"`.
    pub signature: String,
}

/// Sign an artifact for the first generation, with the launcher key.
///
/// The key file is read exactly like [`sign_document`]'s: a 0600 file of 64 hex characters, never an
/// argument and never printed. The write is the same atomic sibling-and-rename, so a crash leaves the
/// previous sidecar or a complete new one.
pub fn sign_sidecar(
    key_file: &Path,
    artifact: &Path,
    version: &str,
    channel: Channel,
    out: &Path,
) -> Result<ArtifactSidecar, SignError> {
    if !version_is_plain(version) {
        return Err(SignError::Version {
            field: VersionField::Release,
            value: version.to_owned(),
        });
    }
    let key = read_seed(key_file)?;
    let bytes = fs::read(artifact).map_err(|source| SignError::Artifact {
        path: artifact.to_owned(),
        source,
    })?;
    let sha256 = sha256_hex(&bytes);
    let message = format!("{version}\n{}\n{sha256}", channel.as_str());
    let signature = key.sign(message.as_bytes());
    let sidecar = ArtifactSidecar {
        version: version.to_owned(),
        channel,
        sha256,
        signature: hex_encode(&signature.to_bytes()),
    };
    let mut bytes = serde_json::to_vec_pretty(&sidecar).map_err(SignError::Serialize)?;
    bytes.push(b'\n');
    write_atomic(out, &bytes).map_err(|source| SignError::Write {
        path: out.to_owned(),
        source,
    })?;
    Ok(sidecar)
}

mod core;

pub use core::{now_ms, sign_document, sign_file, SignRequest};

mod error;

pub use error::SignError;

mod key;

pub(crate) use key::hex_decode;
pub use key::{generate_seed, hex_encode, read_seed, seed_from_hex, sha256_hex, KEY_FILE_MODE};

#[cfg(test)]
mod tests;

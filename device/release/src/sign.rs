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

/// The facts the signer puts into a document, apart from the artifact digest and signature.
#[derive(Clone, Copy, Debug)]
pub struct SignRequest<'a> {
    /// The release version, as `major.minor.patch`.
    pub version: &'a str,
    /// The channel the signature is made for.
    pub channel: Channel,
    /// Where the artifact is fetched from.
    pub artifact_url: &'a str,
    /// The oldest version this release will let a device stay on.
    pub min_version: &'a str,
    /// Millisecond Unix time the document is signed.
    pub issued_at_ms: u64,
    /// Accept a plaintext artifact host on a tunnel the operator names.
    pub allow_plaintext: bool,
}

/// Why the signer refused to produce or write a document.
#[derive(Debug)]
pub enum SignError {
    /// The key file could not be read.
    KeyFile {
        /// The key file that failed.
        path: PathBuf,
        /// The underlying error (never the file's contents).
        source: io::Error,
    },
    /// The key file's mode is readable by someone other than its owner.
    KeyPermissions {
        /// The key file that failed.
        path: PathBuf,
        /// The permission bits as read, masked to `0o777`.
        mode: u32,
    },
    /// The key file is not exactly 64 hex characters (a 32-byte seed).
    Seed,
    /// The artifact could not be read.
    Artifact {
        /// The artifact that failed.
        path: PathBuf,
        /// The underlying error.
        source: io::Error,
    },
    /// One of the versions is not the plain `major.minor.patch` the stager accepts.
    Version {
        /// Which version was malformed.
        field: VersionField,
        /// The string as it was written.
        value: String,
    },
    /// The artifact URL is not one the device will fetch.
    Url(UrlError),
    /// The document could not be serialized.
    Serialize(serde_json::Error),
    /// The document could not be written.
    Write {
        /// The destination that failed.
        path: PathBuf,
        /// The underlying error.
        source: io::Error,
    },
}

impl std::fmt::Display for SignError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SignError::KeyFile { path, source } => {
                write!(f, "cannot read the key file {}: {source}", path.display())
            }
            SignError::KeyPermissions { path, mode } => write!(
                f,
                "the key file {} has mode {mode:04o}; it must be {KEY_FILE_MODE:04o}",
                path.display()
            ),
            SignError::Seed => f.write_str(
                "the key file is not exactly 64 hex characters (a 32-byte ed25519 seed)",
            ),
            SignError::Artifact { path, source } => {
                write!(f, "cannot read the artifact {}: {source}", path.display())
            }
            SignError::Version { field, value } => {
                write!(f, "the {field} {value:?} is not major.minor.patch")
            }
            SignError::Url(error) => write!(f, "the artifact URL is not usable: {error}"),
            SignError::Serialize(error) => {
                write!(f, "cannot serialize the release document: {error}")
            }
            SignError::Write { path, source } => write!(
                f,
                "cannot write the release document {}: {source}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for SignError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            SignError::KeyFile { source, .. }
            | SignError::Artifact { source, .. }
            | SignError::Write { source, .. } => Some(source),
            SignError::Serialize(error) => Some(error),
            SignError::Url(error) => Some(error),
            _ => None,
        }
    }
}

/// Sign one artifact, producing the document a device will verify.
///
/// The signer produces both signatures: the policy signature over every field the device acts on,
/// and the artifact signature over the stager's older three-part message. It refuses first, using
/// the stager's own version shape and the device's own URL rule, so it cannot emit a document that
/// fetches and verifies on a device only to fail at `stage`.
pub fn sign_document(
    key: &SigningKey,
    artifact: &[u8],
    request: &SignRequest<'_>,
) -> Result<ReleaseDocument, SignError> {
    validate_request(request)?;

    let mut document = ReleaseDocument {
        version: request.version.to_owned(),
        channel: request.channel,
        sha256: sha256_hex(artifact),
        artifact_url: request.artifact_url.to_owned(),
        min_version: request.min_version.to_owned(),
        issued_at_ms: request.issued_at_ms,
        artifact_signature: String::new(),
        signature: String::new(),
    };
    let artifact_signature = key.sign(artifact_message(&document).as_bytes());
    let signature = key.sign(canonical_message(&document).as_bytes());
    document.artifact_signature = hex_encode(&artifact_signature.to_bytes());
    document.signature = hex_encode(&signature.to_bytes());
    Ok(document)
}

/// Validate the facts the signer is about to sign, before any file is read or written.
fn validate_request(request: &SignRequest<'_>) -> Result<(), SignError> {
    validate_version(VersionField::Release, request.version)?;
    validate_version(VersionField::Minimum, request.min_version)?;
    parse_release_url_allowing_plaintext(request.artifact_url, request.allow_plaintext)
        .map_err(SignError::Url)?;
    Ok(())
}

/// Read the key and the artifact, sign, and write the document atomically.
pub fn sign_file(
    key_file: &Path,
    artifact_file: &Path,
    request: &SignRequest<'_>,
    out: &Path,
) -> Result<ReleaseDocument, SignError> {
    validate_request(request)?;
    let key = read_seed(key_file)?;
    let artifact = fs::read(artifact_file).map_err(|source| SignError::Artifact {
        path: artifact_file.to_owned(),
        source,
    })?;
    let document = sign_document(&key, &artifact, request)?;

    let mut bytes = serde_json::to_vec_pretty(&document).map_err(SignError::Serialize)?;
    bytes.push(b'\n');
    write_atomic(out, &bytes).map_err(|source| SignError::Write {
        path: out.to_owned(),
        source,
    })?;

    Ok(document)
}

/// Millisecond Unix time, saturating at the epoch for a clock before it.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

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

/// Validate a version with the stager's own rule, before it is signed.
fn validate_version(field: VersionField, value: &str) -> Result<(), SignError> {
    if version_is_plain(value) {
        Ok(())
    } else {
        Err(SignError::Version {
            field,
            value: value.to_owned(),
        })
    }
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

mod key;

pub(crate) use key::hex_decode;
pub use key::{generate_seed, hex_encode, read_seed, seed_from_hex, sha256_hex, KEY_FILE_MODE};

#[cfg(test)]
mod tests;

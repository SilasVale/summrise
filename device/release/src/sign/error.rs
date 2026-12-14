//! The signer's error type: what a refusal says and which source it chains.
//!
//! Split out of `sign` as a pure move; the parent re-exports it so `release::sign::SignError`
//! keeps its path.

use super::*;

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

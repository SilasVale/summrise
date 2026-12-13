//! The `revoke` request and the reasons it can fail.
//!
//! Moved verbatim out of `revocations.rs`; both names are re-exported from the parent, so
//! `crate::revocations::…` and the release crate's re-exports are unchanged.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::sign::SignError;

use super::RevocationError;

/// The facts one `revoke` run has to establish before it signs.
///
/// `document` and `version`/`sha256` are two ways to name the same pair; exactly one is used. `from`
/// is the existing signed list to append to, `None` starts a new one. The key file is read through
/// [`read_seed`], so its mode is checked before any of its contents are used.
#[derive(Clone, Copy, Debug)]
pub struct RevokeRequest<'a> {
    /// An existing `release.json` to take the version and digest from.
    pub document: Option<&'a Path>,
    /// The release version, when no document is given.
    pub version: Option<&'a str>,
    /// The artifact digest, when no document is given.
    pub sha256: Option<&'a str>,
    /// The operator's reason, stored in the new entry and signed with it.
    pub reason: Option<&'a str>,
    /// An existing signed list to append to.
    pub from: Option<&'a Path>,
    /// The 0600 file holding the release key seed.
    pub key_file: &'a Path,
    /// Where the new list is written, atomically.
    pub out: &'a Path,
}

/// Why `revoke` refused to produce or write a list.
#[derive(Debug)]
pub enum RevokeError {
    /// The command's facts are incomplete or contradictory.
    Usage(&'static str),
    /// The key file could not be read, or is not 0600.
    Key(SignError),
    /// The release document could not be read.
    Document {
        /// The document that failed.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
    /// The release document is not JSON this build can read.
    DocumentParse {
        /// The document that failed.
        path: PathBuf,
        /// The parser's error.
        source: serde_json::Error,
    },
    /// The existing revocations list could not be read.
    Existing {
        /// The list that failed.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
    /// The existing revocations list is not JSON this build can read.
    ExistingParse {
        /// The list that failed.
        path: PathBuf,
        /// The parser's error.
        source: serde_json::Error,
    },
    /// The existing list's signature or entries are not usable.
    ExistingSignature(RevocationError),
    /// The version is not the plain `major.minor.patch` the stager accepts.
    Version(String),
    /// The reason contains a line break, which would split the signed entry into two.
    MalformedReason(String),
    /// The digest is not 64 hex characters.
    Sha(String),
    /// A new list would overwrite an existing file without being told to append.
    WouldOverwrite(PathBuf),
    /// The new list could not be signed (typically a duplicate pair).
    List(RevocationError),
    /// The new list could not be serialized.
    Serialize(serde_json::Error),
    /// The new list could not be written.
    Write {
        /// The destination that failed.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
}

impl RevokeError {
    /// Whether this is a command-line shape error (exit 2) rather than a refusal (exit 1).
    pub fn is_usage(&self) -> bool {
        matches!(self, RevokeError::Usage(_))
    }
}

impl fmt::Display for RevokeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RevokeError::Usage(detail) => f.write_str(detail),
            RevokeError::Key(error) => write!(f, "cannot read the release key: {error}"),
            RevokeError::Document { path, source } => {
                write!(
                    f,
                    "cannot read the release document {}: {source}",
                    path.display()
                )
            }
            RevokeError::DocumentParse { path, source } => {
                write!(
                    f,
                    "cannot parse the release document {}: {source}",
                    path.display()
                )
            }
            RevokeError::Existing { path, source } => {
                write!(
                    f,
                    "cannot read the revocations list {}: {source}",
                    path.display()
                )
            }
            RevokeError::ExistingParse { path, source } => {
                write!(
                    f,
                    "cannot parse the revocations list {}: {source}",
                    path.display()
                )
            }
            RevokeError::ExistingSignature(error) => {
                write!(f, "the existing revocations list is not usable: {error}")
            }
            RevokeError::Version(value) => {
                write!(f, "the release version {value:?} is not major.minor.patch")
            }
            RevokeError::MalformedReason(value) => write!(
                f,
                "the reason {value:?} contains a line break; the signed entry is one line"
            ),
            RevokeError::Sha(value) => {
                write!(f, "the artifact sha256 {value:?} is not 64 hex characters")
            }
            RevokeError::WouldOverwrite(path) => write!(
                f,
                "{} already exists; pass --from {} to append to it",
                path.display(),
                path.display()
            ),
            RevokeError::List(error) => write!(f, "cannot sign the revocations list: {error}"),
            RevokeError::Serialize(error) => {
                write!(f, "cannot serialize the revocations list: {error}")
            }
            RevokeError::Write { path, source } => write!(
                f,
                "cannot write the revocations list {}: {source}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for RevokeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            RevokeError::Key(error) => Some(error),
            RevokeError::Document { source, .. }
            | RevokeError::Existing { source, .. }
            | RevokeError::Write { source, .. } => Some(source),
            RevokeError::DocumentParse { source, .. }
            | RevokeError::ExistingParse { source, .. }
            | RevokeError::Serialize(source) => Some(source),
            RevokeError::ExistingSignature(error) | RevokeError::List(error) => Some(error),
            _ => None,
        }
    }
}

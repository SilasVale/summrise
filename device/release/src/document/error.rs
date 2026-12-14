//! Why a release document was refused: the version field a message names, and the refusal
//! itself with its Display and Error impls.
//!
//! Split from `document.rs` (first cut). `super::*` brings the parent imports and the
//! freshness constants the Display messages quote.

use super::*;

/// Which version a [`ReleaseError`] is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VersionField {
    /// The document's version.
    Release,
    /// The document's minimum supported version.
    Minimum,
    /// The device's installed version.
    Installed,
}

impl fmt::Display for VersionField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VersionField::Release => f.write_str("release version"),
            VersionField::Minimum => f.write_str("minimum version"),
            VersionField::Installed => f.write_str("installed version"),
        }
    }
}

/// Why a document was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReleaseError {
    /// The document's ed25519 signature does not verify.
    Signature,
    /// The version is empty or contains a line break, which would make the signed message ambiguous.
    MalformedVersion(String),
    /// The digest is not 64 hex characters.
    MalformedSha(String),
    /// A signed policy field is empty or contains a line break, which would make the message ambiguous.
    MalformedPolicy(&'static str),
    /// The signature is not 64 bytes of hex.
    MalformedSignature(String),
    /// The document was issued longer ago than [`MAX_ISSUED_AGE_MS`].
    Expired {
        /// When the document says it was signed.
        issued_at_ms: u64,
        /// The clock the check used.
        now_ms: u64,
    },
    /// The document claims to have been issued further ahead than [`MAX_ISSUED_FUTURE_MS`].
    IssuedInFuture {
        /// When the document says it was signed.
        issued_at_ms: u64,
        /// The clock the check used.
        now_ms: u64,
    },
    /// The document names a channel this build does not know.
    UnknownChannel(String),
    /// The document is for a channel this device does not accept.
    Channel,
    /// The release is below the minimum version the document itself names.
    BelowMinimum,
    /// The release is older than the installed version: a downgrade.
    OlderThanInstalled,
    /// A version is not `major.minor.patch`.
    Version {
        /// Which version was malformed.
        field: VersionField,
        /// The string as it was written.
        value: String,
    },
}

impl fmt::Display for ReleaseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReleaseError::Signature => f.write_str("the release signature does not verify"),
            ReleaseError::MalformedVersion(value) => write!(
                f,
                "the release version {value:?} is empty or contains a line break"
            ),
            ReleaseError::MalformedSha(value) => {
                write!(f, "the release sha256 {value:?} is not 64 hex characters")
            }
            ReleaseError::MalformedPolicy(field) => {
                write!(f, "the release's {field} is empty or contains a line break")
            }
            ReleaseError::MalformedSignature(value) => {
                write!(f, "the release signature {value:?} is not 64 bytes of hex")
            }
            ReleaseError::Expired {
                issued_at_ms,
                now_ms,
            } => write!(
                f,
                "the release document is stale: issued at {issued_at_ms} ms, now {now_ms} ms, \
                 older than the {} day limit",
                MAX_ISSUED_AGE_MS / (24 * 60 * 60 * 1_000)
            ),
            ReleaseError::IssuedInFuture {
                issued_at_ms,
                now_ms,
            } => write!(
                f,
                "the release document was issued at {issued_at_ms} ms, more than {} minutes ahead \
                 of {now_ms} ms",
                MAX_ISSUED_FUTURE_MS / (60 * 1_000)
            ),
            ReleaseError::UnknownChannel(value) => {
                write!(
                    f,
                    "unknown release channel {value:?}; expected stable or canary"
                )
            }
            ReleaseError::Channel => {
                f.write_str("this device does not accept the release's channel")
            }
            ReleaseError::BelowMinimum => {
                f.write_str("the release version is below the minimum version it names")
            }
            ReleaseError::OlderThanInstalled => f.write_str(
                "the release is older than the installed version; a release that is not newer \
                 than the installed version is a downgrade",
            ),
            ReleaseError::Version { field, value } => {
                write!(f, "the {field} {value:?} is not major.minor.patch")
            }
        }
    }
}

impl std::error::Error for ReleaseError {}

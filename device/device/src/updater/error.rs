//! Why a release could not be downloaded or staged, and how the failure reads.
//!
//! The variants name the surface that failed (URL, HTTP, parse, signature, policy, artifact,
//! staging) so a caller can match on one without parsing a message.

use std::fmt;
use std::io;

use summrise_release::{ReleaseError, RevocationError};

use crate::update::{self, StageError};

/// Why a release could not be downloaded or staged.
#[derive(Debug)]
pub enum UpdateError {
    /// The document URL or the artifact URL is not an absolute http(s) URL.
    InvalidUrl(String),
    /// The build's embedded release key cannot verify anything (a placeholder or malformed key).
    Key(update::KeyError),
    /// The HTTP request failed: DNS, connect, TLS, the total timeout, or an interrupted body.
    Http(reqwest::Error),
    /// The server answered 404 for the document, the artifact, or the revocation list.
    NotFound(String),
    /// The server answered a status outside 2xx (404 is [`UpdateError::NotFound`]; a revocation
    /// list's 403 is treated as absence by `is_missing_revocations`).
    Status {
        /// The URL that answered.
        url: String,
        /// The status code, as a number.
        status: u16,
    },
    /// A redirect chain was longer than [`UpdateConfig::max_redirects`].
    TooManyRedirects(u8),
    /// A redirect pointed at a scheme other than the one the request started on.
    RedirectScheme(String),
    /// A redirect pointed at a host other than the one the request started on.
    RedirectHost {
        /// The host the request started on.
        from: String,
        /// The host the redirect named.
        to: String,
    },
    /// The release document was larger than [`UpdateConfig::max_document_bytes`].
    DocumentTooLarge(u64),
    /// The artifact was larger than [`UpdateConfig::max_artifact_bytes`].
    ArtifactTooLarge(u64),
    /// The managed browser pack was larger than its pinned size.
    BrowserPackTooLarge(u64),
    /// The document is not JSON this build can read.
    Parse(serde_json::Error),
    /// The document's signature, or a signed fact's shape, is invalid.
    Verify(ReleaseError),
    /// The signed document is genuine but this device must not install it.
    Refused(ReleaseError),
    /// The revocations list was larger than the document's byte cap.
    RevocationsTooLarge(u64),
    /// The revocations list at its URL is not JSON this build can read.
    RevocationsParse(serde_json::Error),
    /// The revocations list is genuine but unusable: its signature, shape or age is wrong.
    Revocations(RevocationError),
    /// The signed list withdraws exactly this release.
    Revoked {
        /// The withdrawn version.
        version: String,
        /// The withdrawn artifact digest the document names.
        sha256: String,
        /// Why the list withdraws it, when the operator wrote one.
        reason: Option<String>,
    },
    /// This exact artifact rolled back on this device; an operator must override it by digest.
    RolledBack {
        /// The version the failed artifact claimed.
        version: String,
        /// The digest the document names (and the failed artifact had).
        sha256: String,
        /// Millisecond Unix time the supervisor answered the rollback.
        at_ms: u64,
    },
    /// The artifact body does not hash to the digest the document signed.
    Sha {
        /// The signed digest the body failed to match.
        expected: String,
    },
    /// The verified artifact could not be staged (usually an I/O failure).
    Stage(StageError),
    /// The running executable has no directory to stage beside.
    Io(io::Error),
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UpdateError::InvalidUrl(url) => write!(
                f,
                "the release URL {url:?} is not an absolute http or https URL"
            ),
            UpdateError::Key(error) => write!(f, "refusing the update: {error}"),
            UpdateError::Http(error) => write!(f, "the release could not be fetched: {error}"),
            UpdateError::NotFound(url) => write!(f, "the release was not found at {url} (404)"),
            UpdateError::Status { url, status } => {
                write!(f, "the release URL {url} answered HTTP {status}")
            }
            UpdateError::TooManyRedirects(max) => {
                write!(f, "the release URL redirected more than {max} times")
            }
            UpdateError::RedirectScheme(scheme) => write!(
                f,
                "the release URL redirected to the {scheme:?} scheme, not the scheme it started on"
            ),
            UpdateError::RedirectHost { from, to } => write!(
                f,
                "the release URL redirected from host {from} to a different host {to}"
            ),
            UpdateError::DocumentTooLarge(limit) => write!(
                f,
                "the release document is larger than the {limit}-byte cap"
            ),
            UpdateError::ArtifactTooLarge(limit) => {
                write!(
                    f,
                    "the release artifact is larger than the {limit}-byte cap"
                )
            }
            UpdateError::BrowserPackTooLarge(limit) => {
                write!(
                    f,
                    "the browser pack is larger than its pinned {limit} bytes"
                )
            }
            UpdateError::Parse(error) => write!(f, "the release document is not readable: {error}"),
            UpdateError::Verify(error) => write!(f, "the release document was refused: {error}"),
            UpdateError::Refused(error) => write!(f, "this device refuses the release: {error}"),
            UpdateError::RevocationsTooLarge(limit) => write!(
                f,
                "the revocations list is larger than the {limit}-byte cap"
            ),
            UpdateError::RevocationsParse(error) => {
                write!(f, "the revocations list is not readable: {error}")
            }
            UpdateError::Revocations(error) => {
                write!(f, "the revocations list was refused: {error}")
            }
            UpdateError::Revoked {
                version,
                sha256,
                reason,
            } => {
                let reason = reason
                    .as_deref()
                    .filter(|reason| !reason.is_empty())
                    .unwrap_or("no reason given");
                write!(
                    f,
                    "the release {version} (sha256 {sha256}) is revoked: {reason}"
                )
            }
            UpdateError::RolledBack {
                version,
                sha256,
                at_ms,
            } => write!(
                f,
                "the release {version} (sha256 {sha256}) rolled back on this device at {}; \
                 install it again only with --force-reinstall {sha256} after fixing the cause",
                crate::store::format_utc(at_ms / 1_000)
            ),
            UpdateError::Sha { expected } => {
                write!(
                    f,
                    "the artifact does not hash to the signed sha256 {expected}"
                )
            }
            UpdateError::Stage(error) => write!(f, "the release could not be staged: {error}"),
            UpdateError::Io(error) => write!(f, "the install directory is unknown: {error}"),
        }
    }
}

impl std::error::Error for UpdateError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            UpdateError::Key(error) => Some(error),
            UpdateError::Http(error) => Some(error),
            UpdateError::Parse(error) => Some(error),
            UpdateError::Verify(error) | UpdateError::Refused(error) => Some(error),
            UpdateError::RevocationsParse(error) => Some(error),
            UpdateError::Revocations(error) => Some(error),
            UpdateError::Stage(error) => Some(error),
            UpdateError::Io(error) => Some(error),
            _ => None,
        }
    }
}

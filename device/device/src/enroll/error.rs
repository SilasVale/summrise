//! The enrolment error surface: what the console refused, and why the mode failed.
//!
//! Both types are re-exported at their old `enroll::` paths by the parent.

use std::fmt;
use std::io;
use std::path::PathBuf;

use summrise_protocol::enrollment::EnrollmentError;

use crate::identity;

/// Why the console refused a registration it could read.
///
/// The console answers 403 with a closed-set `{"error":"…"}` code; these are the codes that name a
/// device-side problem, and every other code stays an [`ConsoleRefusal::Other`] so the operator sees
/// what the console actually said instead of a message this mode invented.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ConsoleRefusal {
    /// The one-time code is unknown, expired, or already spent.
    SpentCode,
    /// The Ed25519 signature over `register\n{id}\n{code}\n{ts_ms}` did not verify.
    BadSignature,
    /// `ts_ms` is more than five minutes from the console's clock.
    StaleTimestamp,
    /// A refusal code this build does not know by name.
    Other(String),
}

impl fmt::Display for ConsoleRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConsoleRefusal::SpentCode => {
                f.write_str("the one-time code is unknown, expired, or already spent")
            }
            ConsoleRefusal::BadSignature => {
                f.write_str("the registration signature did not verify")
            }
            ConsoleRefusal::StaleTimestamp => {
                f.write_str("the device clock is more than five minutes from the console's")
            }
            ConsoleRefusal::Other(code) => write!(f, "the console answered {code:?}"),
        }
    }
}

/// Why the enrolment mode could not complete.
#[derive(Debug)]
pub(crate) enum EnrollError {
    /// `console-bootstrap.json` exists but is not the document this build understands.
    Bootstrap(String),
    /// The command line is missing an argument or names a URL that is not absolute http(s).
    Usage,
    /// The console URL is not an absolute https URL, a loopback `http` URL, or has userinfo/query.
    BadUrl(String),
    /// The data directory could not be created.
    DataDir {
        /// The configured data directory.
        path: PathBuf,
        /// The OS error.
        source: io::Error,
    },
    /// The identity file could not be read or minted.
    Identity(identity::IdentityError),
    /// The console could not be reached, or its answer could not be read.
    Console {
        /// The console base URL, or the request URL when it differs.
        url: String,
        /// What went wrong.
        detail: String,
    },
    /// The console answered a status other than 200.
    Status {
        /// The request URL.
        url: String,
        /// The status code.
        status: u16,
    },
    /// The console read the registration and refused it.
    Refused {
        /// The request URL.
        url: String,
        /// The status code (the console's refusals are 403).
        status: u16,
        /// The console's closed-set reason.
        reason: ConsoleRefusal,
    },
    /// The console answered a body that is not a registration response.
    BadResponse {
        /// What about the body was not a registration response.
        detail: String,
    },
    /// An existing `<data>/console.json` could not be read or is not an object.
    ConsoleFile {
        /// The file's path.
        path: PathBuf,
        /// The refusal.
        detail: String,
    },
    /// A token file already exists and `--force` was not given.
    TokenConflict {
        /// The existing file.
        path: PathBuf,
    },
    /// A credential was present but its signature or identity binding did not verify.
    ///
    /// The reason is a fieldless closed-set code: no id, workspace, signature, token or seed is
    /// carried back to the operator.
    Credential(EnrollmentError),
    /// A credential was present but this build pins no console key to verify it against.
    NoConsoleKey,
    /// A file could not be written.
    Write {
        /// The destination.
        path: PathBuf,
        /// The OS error.
        source: io::Error,
    },
    /// Windows could not install or read back the DACL of a file this mode writes.
    ///
    /// A token or key that anybody but SYSTEM and Administrators can read is not written by this
    /// mode; the Win32 refusal already names the path.
    #[cfg(windows)]
    Protect {
        /// The destination.
        path: PathBuf,
        /// The Win32 refusal.
        detail: String,
    },
}

impl EnrollError {
    /// The process exit code the mode's contract assigns this refusal.
    pub(crate) fn exit_code(&self) -> u8 {
        match self {
            EnrollError::Usage | EnrollError::BadUrl(_) | EnrollError::Bootstrap(_) => 2,
            EnrollError::DataDir { .. }
            | EnrollError::Identity(_)
            | EnrollError::Console { .. }
            | EnrollError::Status { .. }
            | EnrollError::Refused { .. }
            | EnrollError::BadResponse { .. }
            | EnrollError::ConsoleFile { .. }
            | EnrollError::TokenConflict { .. }
            | EnrollError::Credential(_)
            | EnrollError::NoConsoleKey
            | EnrollError::Write { .. } => 1,
            #[cfg(windows)]
            EnrollError::Protect { .. } => 1,
        }
    }
}

impl fmt::Display for EnrollError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EnrollError::Bootstrap(detail) => {
                write!(
                    f,
                    "console-bootstrap.json is not readable as a bootstrap: {detail}"
                )
            }
            EnrollError::Usage => f.write_str(
                "--enroll needs <console-url> <code> [--data <data>] [--install <install>] \
                 [--force] [--allow-plaintext]",
            ),
            EnrollError::BadUrl(url) => write!(
                f,
                "the console URL '{url}' must be an absolute https URL with a host and no \
                 userinfo, query or fragment (plain http is allowed only for a loopback host)"
            ),
            EnrollError::DataDir { path, source } => {
                write!(
                    f,
                    "cannot create the data directory {}: {source}",
                    path.display()
                )
            }
            EnrollError::Identity(error) => write!(f, "{error}"),
            EnrollError::Console { url, detail } => {
                write!(f, "cannot reach the console at {url}: {detail}")
            }
            EnrollError::Status { url, status } => {
                write!(f, "the console at {url} answered HTTP {status}")
            }
            EnrollError::Refused {
                url,
                status,
                reason,
            } => {
                write!(
                    f,
                    "the console at {url} refused the registration (HTTP {status}): {reason}"
                )
            }
            EnrollError::BadResponse { detail } => {
                write!(
                    f,
                    "the console did not answer a registration response: {detail}"
                )
            }
            EnrollError::ConsoleFile { path, detail } => {
                write!(
                    f,
                    "cannot use the console link {}: {detail}",
                    path.display()
                )
            }
            EnrollError::TokenConflict { path } => write!(
                f,
                "the console token file {} already exists; pass --force to replace it \
                 (registering again rotates the token)",
                path.display()
            ),
            EnrollError::Credential(reason) => {
                write!(f, "the enrollment credential was refused: {reason}")
            }
            EnrollError::NoConsoleKey => f.write_str(
                "the registration carried a credential but this build pins no console key to verify it",
            ),
            EnrollError::Write { path, source } => {
                write!(f, "cannot write {}: {source}", path.display())
            }
            #[cfg(windows)]
            EnrollError::Protect { path, detail } => write!(
                f,
                "refusing to write {} unprotected: {detail}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for EnrollError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            EnrollError::DataDir { source, .. } | EnrollError::Write { source, .. } => Some(source),
            EnrollError::Identity(error) => Some(error),
            _ => None,
        }
    }
}

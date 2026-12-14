//! The SSH capability's shared types: what a caller may authenticate with, and how a refusal is
//! reported.

use std::fmt;
use std::path::PathBuf;

use serde::Deserialize;

/// The SSH credentials a create may use.
///
/// The `Debug` implementation is redacted: a password and a private-key path are configuration a
/// log line must never carry, and this type is the one place they are held.
#[derive(Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Auth {
    /// Password authentication.
    Password {
        /// The password. Never rendered by `Debug`.
        password: String,
    },
    /// Public-key authentication.
    Key {
        /// An absolute path to an OpenSSH private key. Never rendered by `Debug`.
        path: PathBuf,
    },
}

impl fmt::Debug for Auth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Auth::Password { .. } => f.write_str("Auth::Password { password: <redacted> }"),
            Auth::Key { .. } => f.write_str("Auth::Key { path: <redacted> }"),
        }
    }
}

/// Why an SSH operation was refused or failed.
#[derive(Debug)]
pub enum SshError {
    /// The target is not something this device will connect to.
    InvalidTarget {
        /// What is wrong, with no credential in it.
        message: String,
    },
    /// The private key could not be read. The message deliberately does not contain its path.
    Key {
        /// Why the key was refused.
        message: String,
    },
    /// The server's host key did not match the pinned or supplied fingerprint.
    HostKeyMismatch {
        /// The host the connection was for.
        host: String,
        /// The port the connection was for.
        port: u16,
        /// The fingerprint that was expected.
        expected: String,
        /// The fingerprint the server presented.
        actual: String,
    },
    /// The pinning store could not be read or written, so trust could not be established.
    HostKeyStore {
        /// What failed, with no credential in it.
        message: String,
    },
    /// The connection or its key exchange failed.
    Connect {
        /// The host the connection was for.
        host: String,
        /// The transport's report.
        reason: String,
    },
    /// The server rejected the credentials.
    Authentication {
        /// The host the connection was for.
        host: String,
        /// The server's answer.
        reason: String,
    },
    /// The shell channel could not be opened.
    Channel {
        /// The transport's report.
        message: String,
    },
    /// A write did not finish before its deadline.
    WriteTimeout,
    /// The channel could not carry an operation.
    Backend {
        /// The transport's report.
        message: String,
    },
}

impl fmt::Display for SshError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SshError::InvalidTarget { message } => write!(f, "invalid SSH target: {message}"),
            SshError::Key { message } => write!(f, "the SSH private key was refused: {message}"),
            SshError::HostKeyMismatch {
                host,
                port,
                expected,
                actual,
            } => write!(
                f,
                "the host key for {host}:{port} does not match: expected {expected}, the server presented {actual}"
            ),
            SshError::HostKeyStore { message } => {
                write!(f, "the known-hosts store refused the connection: {message}")
            }
            SshError::Connect { host, reason } => {
                write!(f, "cannot connect to {host}: {reason}")
            }
            SshError::Authentication { host, reason } => {
                write!(f, "the server {host} rejected the credentials: {reason}")
            }
            SshError::Channel { message } => write!(f, "cannot open a shell channel: {message}"),
            SshError::WriteTimeout => f.write_str("the SSH write did not finish before its deadline"),
            SshError::Backend { message } => write!(f, "the SSH channel failed: {message}"),
        }
    }
}

impl std::error::Error for SshError {}

impl From<russh::Error> for SshError {
    fn from(error: russh::Error) -> Self {
        SshError::Backend {
            message: error.to_string(),
        }
    }
}

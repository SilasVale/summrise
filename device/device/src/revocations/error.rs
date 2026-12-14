//! Why a snapshot was not applied or a file not loaded.
//!
//! The set is closed and fieldless: no variant carries a peer id, a workspace or a signature.

use summrise_protocol::revocations::RevocationsError;

/// Why a snapshot was not applied or a file not loaded. Closed and fieldless: no variant carries a
/// peer id, a workspace or a signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StoreError {
    /// The wire body is not a valid v1 snapshot.
    Wire(RevocationsError),
    /// The signature is not the pinned console key's over the canonical message.
    BadSignature,
    /// The snapshot is authentic but names another workspace than the pinned one.
    WorkspaceMismatch,
    /// The stored file is not the wrapper this build wrote, or its body does not verify.
    MalformedFile,
    /// The file could not be read or written.
    Io,
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            StoreError::Wire(error) => return write!(f, "{error}"),
            StoreError::BadSignature => "the revocation snapshot is not signed by the console key",
            StoreError::WorkspaceMismatch => "the revocation snapshot names another workspace",
            StoreError::MalformedFile => "the stored revocation snapshot is not readable",
            StoreError::Io => "the revocation file could not be read or written",
        };
        f.write_str(message)
    }
}

impl std::error::Error for StoreError {}

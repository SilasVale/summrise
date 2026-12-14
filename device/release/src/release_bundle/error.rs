//! The bundle error and its helpers: `release_bundle/error.rs`.
//!
//! Split from `release_bundle.rs`: the definitions are unchanged and the parent
//! re-exports the error and the Result alias.

use super::*;

/// A business failure whose `Display` is the Python helper's message text.
#[derive(Debug)]
pub struct ReleaseBundleError(pub(super) String);

impl fmt::Display for ReleaseBundleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ReleaseBundleError {}

impl From<std::io::Error> for ReleaseBundleError {
    fn from(err: std::io::Error) -> Self {
        ReleaseBundleError(err.to_string())
    }
}

/// Result alias for bundle operations.
pub type Result<T> = std::result::Result<T, ReleaseBundleError>;

pub(super) fn fail<T>(message: impl Into<String>) -> Result<T> {
    Err(ReleaseBundleError(message.into()))
}

pub(super) fn require(condition: bool, message: impl Into<String>) -> Result<()> {
    if condition {
        Ok(())
    } else {
        fail(message)
    }
}

//! Why a node view could not be derived, and how it reads to a caller.
//!
//! Split from `node.rs` by cluster.

use std::fmt;
use std::path::PathBuf;

use crate::identity;

use super::NodeIdError;

/// Why a node view could not be derived.
#[derive(Debug)]
pub(crate) enum NodeError {
    /// No identity file: the node has no id, and the view never mints one.
    NoIdentity {
        /// The identity file's path, so the message names the file without ever naming a secret.
        path: PathBuf,
    },
    /// The identity file exists but could not be read or verified.
    Identity {
        /// The identity file's path.
        path: PathBuf,
        /// The identity refusal.
        source: identity::IdentityError,
    },
    /// The identity's public key is not a canonical node id.
    InvalidId {
        /// The id as read. It is a public key, not a secret.
        value: String,
        /// The shape refusal.
        source: NodeIdError,
    },
}

impl fmt::Display for NodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NodeError::NoIdentity { path } => write!(
                f,
                "no device identity at {}: a node id is read from it, never minted",
                path.display()
            ),
            NodeError::Identity { path, source } => write!(
                f,
                "the device identity {} is unusable: {source}",
                path.display()
            ),
            NodeError::InvalidId { value, source } => write!(
                f,
                "the device identity's public key {value} is not a node id: {source}"
            ),
        }
    }
}

impl std::error::Error for NodeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            NodeError::NoIdentity { .. } => None,
            NodeError::Identity { source, .. } => Some(source),
            NodeError::InvalidId { source, .. } => Some(source),
        }
    }
}

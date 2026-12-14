//! Why a state document was refused, and the sentence an operator reads.

use std::fmt;

use super::SCHEMA_VERSION;

/// Why a document was refused.
#[derive(Debug)]
pub enum StateError {
    /// The document's `schema` is not [`SCHEMA_VERSION`].
    UnsupportedSchema,
    /// The document is not JSON or does not match the schema.
    Invalid(serde_json::Error),
}

impl fmt::Display for StateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StateError::UnsupportedSchema => {
                write!(
                    f,
                    "unsupported state schema; this build understands {SCHEMA_VERSION}"
                )
            }
            StateError::Invalid(error) => write!(f, "invalid state document: {error}"),
        }
    }
}

impl std::error::Error for StateError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            StateError::UnsupportedSchema => None,
            StateError::Invalid(error) => Some(error),
        }
    }
}

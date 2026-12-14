//! A node's id and the shape refusal that keeps it canonical.
//!
//! Split from `node.rs` by cluster.

use std::fmt;

/// A node's id: this device's Ed25519 peer id, exactly 64 lowercase hex characters.
///
/// The type is the validation: the only way in is [`NodeId::parse`], so an id that reaches the
/// console channel, the mesh, a grant or the panel address is already canonical. Lowercase only -
/// the console canonicalises, and two spellings of one key would be two names for one node.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct NodeId(String);

/// Why a string is not a node id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NodeIdError {
    /// The id is not exactly 64 characters (short or long).
    Length {
        /// The rejected length, in bytes.
        len: usize,
    },
    /// A character is not a lowercase hex digit: uppercase letters and anything outside
    /// `[0-9a-f]` are refused.
    NotLowercaseHex {
        /// The byte offset of the character.
        index: usize,
        /// The rejected character.
        ch: char,
    },
}

impl NodeId {
    /// Parse and validate a node id.
    pub(crate) fn parse(value: &str) -> Result<NodeId, NodeIdError> {
        if value.len() != 64 {
            return Err(NodeIdError::Length { len: value.len() });
        }
        for (index, ch) in value.char_indices() {
            if !ch.is_ascii_digit() && !('a'..='f').contains(&ch) {
                return Err(NodeIdError::NotLowercaseHex { index, ch });
            }
        }
        Ok(NodeId(value.to_owned()))
    }

    /// The id as a string slice.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether the console channel's registered id names this node.
    ///
    /// Both sides are [`NodeId`] before they are compared, so the answer is about keys, never
    /// spellings: the console canonicalises its id to lowercase hex, and a second spelling of one
    /// key is not a second node. An id that is not a canonical node id names no node at all.
    pub(crate) fn names_channel(&self, channel_id: &str) -> bool {
        NodeId::parse(channel_id).is_ok_and(|channel| &channel == self)
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Display for NodeIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NodeIdError::Length { len } => write!(
                f,
                "a node id is exactly 64 lowercase hex characters, not {len}"
            ),
            NodeIdError::NotLowercaseHex { index, ch } => write!(
                f,
                "a node id is lowercase hex; {ch:?} at byte {index} is not"
            ),
        }
    }
}

impl std::error::Error for NodeIdError {}

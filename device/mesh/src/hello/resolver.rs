//! Resolving a peer id to the pin the server knows for it.
//!
//! Split from `hello.rs` (fourth cut). The `HashMap` impl is the test and small-deployment
//! resolver; `super::*` brings the parent imports.

use std::collections::HashMap;

use super::*;

/// Resolve a peer id to the pin the server knows for it.
///
/// Returning `None` is a refusal. There is deliberately no default pin.
pub trait PinResolver: Send + Sync {
    /// The pinned key for `peer_id`, if this server knows the peer.
    fn resolve(&self, peer_id: &str) -> Option<PublicKey>;
}

impl PinResolver for HashMap<String, PublicKey> {
    fn resolve(&self, peer_id: &str) -> Option<PublicKey> {
        self.get(peer_id).copied()
    }
}

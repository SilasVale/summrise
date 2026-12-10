//! `PeerRevocations v1`: the signed, monotonic, full snapshot of revoked peer ids.
//!
//! This is the console's control-plane fact, signed by the one grant key a device already pins.
//! It is a wire type only: the device stores and enforces it, the console mints it, and the mesh
//! never reads it. The snapshot is complete, not a delta: a reader that has epoch N knows every
//! revocation at or below N, and only a strictly higher epoch may replace it.
//!
//! Two rules hold for every reader here, as for the other versioned shapes:
//!
//! * **An unknown `v` is refused whole.** A reader never partially decodes a shape it does not know.
//! * **No error carries a value.** The closed set is fieldless, so a refusal can never leak a peer
//!   id, a workspace id or the signature back to a caller.
//!
//! The list is canonical: strictly ascending, no duplicates, every entry 64 lowercase hex, at most
//! [`MAX_REVOKED_PEERS`]. A malformed list is refused rather than sorted, because sorting would
//! hide a writer that disagrees with the signed bytes.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// The one shape this build writes.
pub const REVOCATIONS_VERSION: u8 = 1;

/// How many revoked peer ids one snapshot may carry.
pub const MAX_REVOKED_PEERS: usize = 4096;

/// Why a revocation snapshot was refused. Closed and fieldless: no error carries an id, a
/// workspace, a peer or the signature back to a caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevocationsError {
    /// A version was present but is not [`REVOCATIONS_VERSION`].
    UnsupportedVersion,
    /// A required member is missing, mistyped, or not a canonical hex value of its length.
    Malformed,
    /// The signature is not the pinned console key's over the canonical message.
    BadSignature,
    /// The snapshot is authentic but names another workspace than the one this device pinned.
    WorkspaceMismatch,
    /// The full snapshot names more peers than [`MAX_REVOKED_PEERS`].
    PeerCapExceeded,
}

impl fmt::Display for RevocationsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            RevocationsError::UnsupportedVersion => "unsupported revocations version",
            RevocationsError::Malformed => "malformed revocations",
            RevocationsError::BadSignature => "bad revocations signature",
            RevocationsError::WorkspaceMismatch => "revocations name another workspace",
            RevocationsError::PeerCapExceeded => "revocations name too many peers",
        };
        f.write_str(message)
    }
}

impl std::error::Error for RevocationsError {}

/// Exactly `bytes` ASCII characters from `[0-9a-f]`. Uppercase and short forms are both refused.
fn is_lower_hex(value: &str, bytes: usize) -> bool {
    value.len() == bytes
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

fn member<'a>(
    object: &'a serde_json::Map<String, Value>,
    name: &str,
) -> Result<&'a Value, RevocationsError> {
    object.get(name).ok_or(RevocationsError::Malformed)
}

fn member_u64(
    object: &serde_json::Map<String, Value>,
    name: &str,
) -> Result<u64, RevocationsError> {
    member(object, name)?
        .as_u64()
        .ok_or(RevocationsError::Malformed)
}

fn member_str<'a>(
    object: &'a serde_json::Map<String, Value>,
    name: &str,
) -> Result<&'a str, RevocationsError> {
    member(object, name)?
        .as_str()
        .ok_or(RevocationsError::Malformed)
}

/// One canonical peer id: 64 lowercase hex characters, nothing else.
fn is_peer_id(value: &str) -> bool {
    is_lower_hex(value, 64)
}

/// The peers, checked whole: bounded, each canonical, strictly ascending.
fn validate_peers(peers: Vec<String>) -> Result<Vec<String>, RevocationsError> {
    if peers.len() > MAX_REVOKED_PEERS {
        return Err(RevocationsError::PeerCapExceeded);
    }
    if peers.iter().any(|peer| !is_peer_id(peer)) {
        return Err(RevocationsError::Malformed);
    }
    if peers.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(RevocationsError::Malformed);
    }
    Ok(peers)
}

/// `PeerRevocations v1`: `{ "v", "workspace", "revocation_epoch", "issued_at_ms", "peers", "signature" }`.
///
/// Every field is validated on read: a v1 body is never partially decoded, and an unknown `v` is
/// refused before any of it is believed. The struct is crypto-free on purpose (the protocol crate
/// pins no key); the signature's shape is checked here and its bytes by the device's store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PeerRevocationsV1 {
    /// The shape's version; always [`REVOCATIONS_VERSION`] for a validated value.
    pub v: u8,
    /// The workspace this snapshot belongs to, as 32 lowercase hex characters.
    pub workspace: String,
    /// The snapshot's own epoch. Monotonic: only a strictly higher one replaces a stored pin.
    pub revocation_epoch: u64,
    /// When the console signed the snapshot, in Unix milliseconds.
    ///
    /// It travels so the signed bytes are complete, but it is not trusted for freshness: the
    /// monotonic `revocation_epoch` is what a device compares.
    pub issued_at_ms: u64,
    /// Every revoked peer id, ascending and unique.
    pub peers: Vec<String>,
    /// The console grant key's Ed25519 signature, as 128 lowercase hex characters.
    pub signature: String,
}

impl PeerRevocationsV1 {
    /// Build and validate a v1 snapshot.
    pub fn new(
        workspace: &str,
        revocation_epoch: u64,
        issued_at_ms: u64,
        peers: Vec<String>,
        signature: &str,
    ) -> Result<Self, RevocationsError> {
        if !is_lower_hex(workspace, 32) || !is_lower_hex(signature, 128) {
            return Err(RevocationsError::Malformed);
        }
        Ok(Self {
            v: REVOCATIONS_VERSION,
            workspace: workspace.to_owned(),
            revocation_epoch,
            issued_at_ms,
            peers: validate_peers(peers)?,
            signature: signature.to_owned(),
        })
    }

    /// Read a body, re-applying every validation rule. A missing `v` is malformed; a present but
    /// unknown `v` is refused whole rather than decoded as the fields this build knows.
    pub fn from_value(value: &Value) -> Result<Self, RevocationsError> {
        let object = value.as_object().ok_or(RevocationsError::Malformed)?;
        match member_u64(object, "v")? {
            v if v == u64::from(REVOCATIONS_VERSION) => {}
            _ => return Err(RevocationsError::UnsupportedVersion),
        }
        let peers = member(object, "peers")?
            .as_array()
            .ok_or(RevocationsError::Malformed)?
            .iter()
            .map(|peer| {
                peer.as_str()
                    .map(str::to_owned)
                    .ok_or(RevocationsError::Malformed)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Self::new(
            member_str(object, "workspace")?,
            member_u64(object, "revocation_epoch")?,
            member_u64(object, "issued_at_ms")?,
            peers,
            member_str(object, "signature")?,
        )
    }

    /// The exact bytes the console grant key signs: one field per line, no trailing newline.
    ///
    /// The peer list is one comma-joined line in its canonical order, so the signed bytes are a
    /// function of the snapshot and nothing else.
    pub fn canonical_message(&self) -> String {
        format!(
            "revocations\n{}\n{}\n{}\n{}\n{}",
            self.v,
            self.workspace,
            self.revocation_epoch,
            self.issued_at_ms,
            self.peers.join(",")
        )
    }

    /// Whether one peer id is revoked by this snapshot.
    pub fn is_revoked(&self, peer: &str) -> bool {
        self.peers
            .binary_search_by(|entry| entry.as_str().cmp(peer))
            .is_ok()
    }

    /// The revoked peer ids in canonical order.
    pub fn peer_ids(&self) -> &[String] {
        &self.peers
    }
}

impl<'de> Deserialize<'de> for PeerRevocationsV1 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Self::from_value(&value).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> PeerRevocationsV1 {
        PeerRevocationsV1::new(
            &"ab".repeat(16),
            3,
            1_700_000_000_000,
            vec!["11".repeat(32), "aa".repeat(32)],
            &"22".repeat(64),
        )
        .expect("a valid snapshot")
    }

    #[test]
    fn the_canonical_message_is_one_field_per_line_in_canonical_order() {
        assert_eq!(
            snapshot().canonical_message(),
            format!(
                "revocations\n1\n{}\n3\n1700000000000\n{},{}",
                "ab".repeat(16),
                "11".repeat(32),
                "aa".repeat(32)
            )
        );
    }

    #[test]
    fn a_peer_is_found_by_exact_id_only() {
        let snapshot = snapshot();
        assert!(snapshot.is_revoked(&"11".repeat(32)));
        assert!(!snapshot.is_revoked(&"12".repeat(32)));
        assert!(!snapshot.is_revoked(""));
    }

    #[test]
    fn an_empty_list_is_a_valid_snapshot() {
        let empty = PeerRevocationsV1::new(
            &"ab".repeat(16),
            4,
            1_700_000_000_001,
            Vec::new(),
            &"22".repeat(64),
        )
        .expect("an empty full snapshot is valid");
        assert!(empty.peer_ids().is_empty());
        assert!(empty.canonical_message().ends_with('\n'));
    }
}

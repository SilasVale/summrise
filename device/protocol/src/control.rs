//! The device's subscription and control state: the signed control-state snapshot a frame may
//! carry, the subscription ask/end members, and their closed wire shapes.
//!
//! Extracted from `lib.rs`; `is_lower_hex` stays at the crate root because the entry and token
//! scope clusters share it too.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use super::is_lower_hex;

/// The one control-state shape this build understands.
pub const CONTROL_STATE_VERSION: u8 = 1;

/// Why a control-state body was refused. Closed set: no id, workspace or signature in a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlStateError {
    /// The body names a version this build does not know; it is refused whole.
    UnsupportedVersion,
    /// A required member is missing, malformed or of the wrong shape.
    Malformed,
}

impl std::fmt::Display for ControlStateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ControlStateError::UnsupportedVersion => {
                f.write_str("unsupported control state version")
            }
            ControlStateError::Malformed => f.write_str("malformed control state"),
        }
    }
}

impl std::error::Error for ControlStateError {}

fn member_u64(
    object: &serde_json::Map<String, Value>,
    name: &str,
) -> Result<u64, ControlStateError> {
    match object.get(name) {
        Some(Value::Number(number)) => number.as_u64().ok_or(ControlStateError::Malformed),
        _ => Err(ControlStateError::Malformed),
    }
}

/// `ControlState v1`: `{ "v": 1, "workspace", "grant_epoch", "issued_at_ms", "signature" }`.
///
/// Every field is validated on read, the same way [`EnrollmentV1`] is: a v1 body is never partially
/// decoded, and an unknown `v` is refused before any of it is believed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ControlStateV1 {
    /// The shape's version; always [`CONTROL_STATE_VERSION`] for a validated value.
    pub v: u8,
    /// The workspace this epoch belongs to, as 32 lowercase hex characters.
    pub workspace: String,
    /// The signer's current epoch for that workspace.
    pub grant_epoch: u64,
    /// When the console signed the fact, in Unix milliseconds.
    pub issued_at_ms: u64,
    /// The console grant key's Ed25519 signature, as 128 lowercase hex characters.
    pub signature: String,
}

impl ControlStateV1 {
    /// Build and validate a v1 fact.
    pub fn new(
        workspace: &str,
        grant_epoch: u64,
        issued_at_ms: u64,
        signature: &str,
    ) -> Result<Self, ControlStateError> {
        if !is_lower_hex(workspace, 32) || !is_lower_hex(signature, 128) {
            return Err(ControlStateError::Malformed);
        }
        Ok(Self {
            v: CONTROL_STATE_VERSION,
            workspace: workspace.to_owned(),
            grant_epoch,
            issued_at_ms,
            signature: signature.to_owned(),
        })
    }

    /// Read a body, re-applying every validation rule. A missing `v` is not v1; a present but
    /// unknown `v` is refused whole rather than decoded as the fields this build knows.
    pub fn from_value(value: &Value) -> Result<Self, ControlStateError> {
        let object = value.as_object().ok_or(ControlStateError::Malformed)?;
        let v = match object.get("v") {
            Some(Value::Number(number)) => number.as_u64().ok_or(ControlStateError::Malformed)?,
            _ => return Err(ControlStateError::Malformed),
        };
        if v != u64::from(CONTROL_STATE_VERSION) {
            return Err(ControlStateError::UnsupportedVersion);
        }
        Self::new(
            match object.get("workspace") {
                Some(Value::String(text)) => text,
                _ => return Err(ControlStateError::Malformed),
            },
            member_u64(object, "grant_epoch")?,
            member_u64(object, "issued_at_ms")?,
            match object.get("signature") {
                Some(Value::String(text)) => text,
                _ => return Err(ControlStateError::Malformed),
            },
        )
    }

    /// The exact bytes the console grant key signs: one field per line, no trailing newline.
    pub fn canonical_message(&self) -> String {
        format!(
            "control\n{}\n{}\n{}\n{}",
            self.v, self.workspace, self.grant_epoch, self.issued_at_ms
        )
    }
}

impl<'de> Deserialize<'de> for ControlStateV1 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Self::from_value(&value).map_err(serde::de::Error::custom)
    }
}

/// A subscription: which session to follow, and the byte offset to start from.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Subscribe {
    /// The terminal session id `terminal.create` returned.
    pub session_id: String,
    /// The byte offset the subscriber already has; 0 replays everything retained.
    #[serde(default)]
    pub from: u64,
}

/// Where a device-event subscription starts.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EventsSubscribe {
    /// The first sequence to deliver; 0 replays whatever the journal still retains.
    #[serde(default)]
    pub from_seq: u64,
}

/// The end of a subscription.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Unsubscribe {
    /// The id of the `subscribe` frame this ends.
    pub sub: u64,
}

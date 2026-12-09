//! Enrollment v1: the inert, signed `(workspace, node, peer key)` credential.
//!
//! This is a wire type only — it has no caller in this slice. The console mints it and the device
//! verifies it in P3-2; the authority check and the single audit row stay in the device's existing
//! dispatch seam, and a control frame remains a non-call that writes no row.
//!
//! Two rules hold for every reader here:
//!
//! * **`v` absent means legacy.** A value with no version is carried unchanged, never read as v1.
//! * **An unknown `v` is refused whole.** A reader never partially decodes a shape it does not know.
//!
//! As with [`crate::ServiceUri`], serde re-applies validation on read; a wire value cannot smuggle
//! an unvalidated id past the type.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// The one shape this build writes.
pub const ENROLLMENT_VERSION: u8 = 1;

/// Why an enrollment value was refused. The set is closed and every variant is fieldless: no error
/// carries an id, a workspace or the signature back to a caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnrollmentError {
    /// A version was present but is not [`ENROLLMENT_VERSION`].
    UnsupportedVersion,
    /// A required member is missing, mistyped, or not a lowercase hex id of the exact length.
    Malformed,
    /// The signature is not exactly 128 lowercase hex characters.
    BadSignature,
    /// `node` and `peer_key` name two different identities; they must be equal on the wire.
    NodeMismatch,
    /// The device verifier's key did not match `peer_key` (P3-2; this inert type never raises it).
    KeyMismatch,
}

impl fmt::Display for EnrollmentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            EnrollmentError::UnsupportedVersion => "unsupported enrollment version",
            EnrollmentError::Malformed => "malformed enrollment",
            EnrollmentError::BadSignature => "bad enrollment signature",
            EnrollmentError::NodeMismatch => "enrollment node and peer key disagree",
            EnrollmentError::KeyMismatch => "enrollment peer key does not match the device",
        };
        f.write_str(message)
    }
}

impl std::error::Error for EnrollmentError {}

/// Exactly `bytes` ASCII characters from `[0-9a-f]`. Uppercase and short forms are both refused.
fn is_lower_hex(value: &str, bytes: usize) -> bool {
    value.len() == bytes
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

fn hex_member<'a>(
    object: &'a serde_json::Map<String, Value>,
    name: &str,
    bytes: usize,
) -> Result<&'a str, EnrollmentError> {
    match object.get(name) {
        Some(Value::String(text)) if is_lower_hex(text, bytes) => Ok(text),
        _ => Err(EnrollmentError::Malformed),
    }
}

fn u64_member(object: &serde_json::Map<String, Value>, name: &str) -> Result<u64, EnrollmentError> {
    match object.get(name) {
        Some(Value::Number(number)) => number.as_u64().ok_or(EnrollmentError::Malformed),
        _ => Err(EnrollmentError::Malformed),
    }
}

/// The v1 credential body: `{ "v", "workspace", "node", "peer_key", "grant_epoch",
/// "issued_at_ms" }`. Construct one with [`EnrollmentV1::new`] or read one with
/// [`EnrollmentV1::from_value`]; both validate every member.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EnrollmentV1 {
    /// The shape's version; always [`ENROLLMENT_VERSION`] for a validated value.
    pub v: u8,
    /// The 32-lower-hex workspace id.
    pub workspace: String,
    /// The 64-lower-hex node id.
    pub node: String,
    /// The same 64-lower-hex identity, named by its key.
    pub peer_key: String,
    /// The epoch floor carried at issue.
    pub grant_epoch: u64,
    /// When the console issued the credential, in Unix milliseconds.
    pub issued_at_ms: u64,
}

impl EnrollmentV1 {
    /// Build and validate a v1 credential. `node` and `peer_key` must be the same identity.
    pub fn new(
        workspace: &str,
        node: &str,
        peer_key: &str,
        grant_epoch: u64,
        issued_at_ms: u64,
    ) -> Result<Self, EnrollmentError> {
        if !is_lower_hex(workspace, 32) || !is_lower_hex(node, 64) || !is_lower_hex(peer_key, 64) {
            return Err(EnrollmentError::Malformed);
        }
        if node != peer_key {
            return Err(EnrollmentError::NodeMismatch);
        }
        Ok(Self {
            v: ENROLLMENT_VERSION,
            workspace: workspace.to_owned(),
            node: node.to_owned(),
            peer_key: peer_key.to_owned(),
            grant_epoch,
            issued_at_ms,
        })
    }

    /// Read a v1 body, re-applying every validation rule. A missing `v` is not v1; a present but
    /// unknown `v` is refused whole rather than decoded as the fields this build knows.
    pub fn from_value(value: &Value) -> Result<Self, EnrollmentError> {
        let object = value.as_object().ok_or(EnrollmentError::Malformed)?;
        let v = match object.get("v") {
            Some(Value::Number(number)) => number.as_u64().ok_or(EnrollmentError::Malformed)?,
            _ => return Err(EnrollmentError::Malformed),
        };
        if v != u64::from(ENROLLMENT_VERSION) {
            return Err(EnrollmentError::UnsupportedVersion);
        }
        Self::new(
            hex_member(object, "workspace", 32)?,
            hex_member(object, "node", 64)?,
            hex_member(object, "peer_key", 64)?,
            u64_member(object, "grant_epoch")?,
            u64_member(object, "issued_at_ms")?,
        )
    }

    /// Whether this build knows the shape's version.
    pub fn understood(&self) -> bool {
        self.v == ENROLLMENT_VERSION
    }

    /// The exact bytes signed by the console grant key: one field per line, no trailing newline.
    pub fn canonical_message(&self) -> String {
        format!(
            "enrollment\n{}\n{}\n{}\n{}\n{}\n{}",
            self.v, self.workspace, self.node, self.peer_key, self.grant_epoch, self.issued_at_ms
        )
    }
}

impl<'de> Deserialize<'de> for EnrollmentV1 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Self::from_value(&value).map_err(serde::de::Error::custom)
    }
}

/// The returned envelope: `{ "enrollment": { ... }, "signature": "<128 hex>" }`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EnrollmentEnvelope {
    /// The validated credential body.
    pub enrollment: EnrollmentV1,
    /// The console grant key's Ed25519 signature over [`EnrollmentV1::canonical_message`].
    pub signature: String,
}

impl EnrollmentEnvelope {
    /// Read an envelope, re-applying body and signature validation.
    pub fn from_value(value: &Value) -> Result<Self, EnrollmentError> {
        let object = value.as_object().ok_or(EnrollmentError::Malformed)?;
        let enrollment =
            EnrollmentV1::from_value(object.get("enrollment").ok_or(EnrollmentError::Malformed)?)?;
        let signature = match object.get("signature") {
            Some(Value::String(text)) if is_lower_hex(text, 128) => text.clone(),
            _ => return Err(EnrollmentError::BadSignature),
        };
        Ok(Self {
            enrollment,
            signature,
        })
    }

    /// The signed bytes, delegated to the body.
    pub fn canonical_message(&self) -> String {
        self.enrollment.canonical_message()
    }
}

impl<'de> Deserialize<'de> for EnrollmentEnvelope {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Self::from_value(&value).map_err(serde::de::Error::custom)
    }
}

/// The dual-read shape. An unversioned value (including today's registration response, which has
/// no `enrollment` member at all) is the legacy path and is carried unchanged; an unknown version
/// is refused whole rather than guessed at.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Value", into = "Value")]
pub enum Enrollment {
    /// The legacy shape, byte for byte.
    Legacy(Value),
    /// The versioned signed credential.
    V1(EnrollmentEnvelope),
}

impl Enrollment {
    /// Read either shape, refusing an unknown version whole.
    pub fn from_value(value: &Value) -> Result<Self, EnrollmentError> {
        let object = match value.as_object() {
            Some(object) => object,
            None => return Ok(Self::Legacy(value.clone())),
        };
        let Some(inner) = object.get("enrollment") else {
            return Ok(Self::Legacy(value.clone()));
        };
        // A present `enrollment` member is the new shape's marker: if it is not an object it is a
        // broken v1, not a legacy value to carry blind (the legacy shape has no such member).
        let Some(inner) = inner.as_object() else {
            return Err(EnrollmentError::Malformed);
        };
        match inner.get("v") {
            None => Ok(Self::Legacy(value.clone())),
            Some(Value::Number(number))
                if number.as_u64() == Some(u64::from(ENROLLMENT_VERSION)) =>
            {
                Ok(Self::V1(EnrollmentEnvelope::from_value(value)?))
            }
            Some(_) => Err(EnrollmentError::UnsupportedVersion),
        }
    }
}

impl TryFrom<Value> for Enrollment {
    type Error = EnrollmentError;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        Self::from_value(&value)
    }
}

impl From<Enrollment> for Value {
    fn from(value: Enrollment) -> Self {
        match value {
            Enrollment::Legacy(raw) => raw,
            Enrollment::V1(envelope) => serde_json::to_value(envelope).expect("a wire shape"),
        }
    }
}

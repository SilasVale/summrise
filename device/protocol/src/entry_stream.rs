//! The multi-frame entry stream: the frame kinds, the downstream stream frame and the upstream
//! frame the console and a device exchange on one frame id.
//!
//! Extracted from `lib.rs`; the entry call and its body ceilings live in `entry`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    EntryCallError, ENTRY_CALL_VERSION, MAX_ENTRY_STREAM_CHUNK_BYTES, MAX_ENTRY_STREAM_UP_BYTES,
};

/// Which frame of a downstream stream this is. The wire words are the lowercase names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamKind {
    /// Payload bytes follow in `body_b64`.
    Chunk,
    /// The stream ended normally; no payload follows.
    End,
    /// The stream failed; `code` names the closed refusal.
    Error,
}

/// One frame of the multi-frame answer to a [`ENTRY_OP_STREAM_REQUEST`] call.
///
/// On the wire it rides a frame of its own: `{"id": N, "entry_stream": {"v": 1, ...}}`, where
/// `N` is the call's frame id. The shape is frozen and closed (`deny_unknown_fields`, no
/// status or header member): `chunk` carries `body_b64` and no `code`, `end` carries neither,
/// and `error` carries `code` and no `body_b64`; an absent member is absent on the wire, never
/// `null`. `seq` starts at 0 and increases per stream; this shape judges only one frame's
/// `seq` type and range, while ordering and duplicate refusal belong to the receiving
/// registry. An over-cap frame is refused as [`EntryCallError::Malformed`], the closed answer
/// no new error variant is minted for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryStreamFrame {
    /// The schema version; only [`ENTRY_CALL_VERSION`] is understood.
    pub v: u8,
    /// Which frame of the stream this is.
    pub kind: StreamKind,
    /// This frame's place in the stream: 0 for the first frame, then one per frame.
    pub seq: u64,
    /// The payload chunk, base64 as the http body spells it. Present on `chunk` only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body_b64: Option<String>,
    /// The closed refusal code. Present on `error` only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

impl EntryStreamFrame {
    /// Check the version, the kind's field exclusion and the serialized cap (one frame only).
    pub fn validate(&self) -> Result<(), EntryCallError> {
        if self.v != ENTRY_CALL_VERSION {
            return Err(EntryCallError::Malformed);
        }
        let shape_ok = match self.kind {
            StreamKind::Chunk => self.body_b64.is_some() && self.code.is_none(),
            StreamKind::End => self.body_b64.is_none() && self.code.is_none(),
            StreamKind::Error => self.code.is_some() && self.body_b64.is_none(),
        };
        if !shape_ok {
            return Err(EntryCallError::Malformed);
        }
        if serde_json::to_vec(self).map_or(true, |text| text.len() > MAX_ENTRY_STREAM_CHUNK_BYTES) {
            return Err(EntryCallError::Malformed);
        }
        Ok(())
    }
}

/// One upstream frame of a stream: what the entry door says back on the stream's frame id.
///
/// On the wire it rides a frame of its own: `{"id": N, "entry_stream_up": {"v": 1, ...}}`.
/// `body` is the machine-readable message the receiver's closed set judges; this shape owns
/// only the version and its own serialized cap ([`MAX_ENTRY_STREAM_UP_BYTES`]), refused like
/// the downstream cap as [`EntryCallError::Malformed`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryStreamUp {
    /// The schema version; only [`ENTRY_CALL_VERSION`] is understood.
    pub v: u8,
    /// The upstream message, judged by the receiving slice's closed set.
    pub body: Value,
}

impl EntryStreamUp {
    /// Check the version and the serialized cap (this one frame only).
    pub fn validate(&self) -> Result<(), EntryCallError> {
        if self.v != ENTRY_CALL_VERSION {
            return Err(EntryCallError::Malformed);
        }
        if serde_json::to_vec(self).map_or(true, |text| text.len() > MAX_ENTRY_STREAM_UP_BYTES) {
            return Err(EntryCallError::Malformed);
        }
        Ok(())
    }
}

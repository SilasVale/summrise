//! The answer a device sends back for a frame: the correlation id, the optional journal sequence
//! and the JSON-RPC body, which is exactly one of a result and an error.
//!
//! Extracted from `lib.rs`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The answer a device sends back for a frame.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Answer {
    /// The correlation id the frame carried.
    pub id: u64,
    /// The machine journal's `seq` for the outcome half, when the device named one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub journal_seq: Option<u64>,
    /// The JSON-RPC body: exactly one of `result` and `error`.
    #[serde(flatten)]
    pub body: Body,
}

/// The JSON-RPC body of an answer.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Body {
    /// A successful call's body.
    Result { result: Value },
    /// A failed call's body.
    Error { error: Value },
}

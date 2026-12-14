//! The registration wire bodies: the request the console accepts and the two answers it sends.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::MeshDelivery;

/// The registration request the console's `POST /devices` accepts.
#[derive(Serialize)]
pub(super) struct RegisterBody<'a> {
    pub(super) id: &'a str,
    pub(super) public_key: &'a str,
    pub(super) code: &'a str,
    pub(super) ts_ms: u64,
    pub(super) signature: &'a str,
}

/// The registration response, of which this mode keeps the id and token.
#[derive(Deserialize)]
pub(super) struct RegisterResponse {
    pub(super) id: String,
    pub(super) token: String,
    /// The signed credential, absent in a legacy answer. Kept as a value so the P3-1 dual-read
    /// type applies all its validation rules (including whole-value refusal of an unknown `v`).
    #[serde(default)]
    pub(super) enrollment: Option<Value>,
    /// The workspace's mesh broker record, absent when the workspace has none.
    #[serde(default)]
    pub(super) mesh: Option<MeshDelivery>,
}

/// The console's refusal body: `{"error":"<closed-set code>"}`.
#[derive(Deserialize)]
pub(super) struct ErrorBody {
    pub(super) error: String,
}

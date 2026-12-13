//! The request and answer shapes of the operator's own doors: sign-in, enrollment and
//! device registration, on the wire exactly as their handlers exchange them.
//!
//! Split from `http.rs` as one contiguous section: the five serde structs the session,
//! enrollment and registration routes deserialize or answer with. The parent re-imports
//! them so every sibling keeps naming them through `super::*`; the structs and their
//! fields are `pub(super)` because those siblings construct and read them.

use serde::{Deserialize, Serialize};

use crate::codes::EnrollmentStatus;
use crate::devices::Device;
use crate::workspace::StoredMesh;
use summrise_protocol::enrollment::EnrollmentEnvelope;

#[derive(Deserialize)]
pub(super) struct AuthRequest {
    /// The operator token, typed into the sign-in form.
    #[serde(default)]
    pub(super) token: Option<String>,
    /// A one-time code from `--login-link`, which the link puts in the URL.
    #[serde(default)]
    pub(super) code: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct RegisterDevice {
    pub(super) id: String,
    pub(super) public_key: String,
    /// The one-time code the operator minted; spent by this registration.
    pub(super) code: String,
    /// The device's clock when it signed, in Unix milliseconds.
    pub(super) ts_ms: u64,
    /// The Ed25519 signature over `register\n{id}\n{code}\n{ts_ms}`, in hex.
    pub(super) signature: String,
    /// An optional display name. It is not covered by the signature; it is presentation only.
    #[serde(default)]
    pub(super) name: Option<String>,
}

#[derive(Serialize)]
pub(super) struct AuthResponse {
    pub(super) token: String,
    pub(super) expires_at_ms: u64,
}

#[derive(Serialize)]
pub(super) struct EnrollResponse {
    pub(super) code: String,
    pub(super) expires_at_ms: u64,
    #[serde(flatten)]
    pub(super) status: EnrollmentStatus,
}

#[derive(Serialize)]
pub(super) struct RegisterResponse {
    #[serde(flatten)]
    pub(super) device: Device,
    /// The channel token. Returned once, never again; the registry keeps only its hash.
    pub(super) token: String,
    /// P3-2: the signed `(workspace, node, peer key)` credential, emitted only under
    /// `SUMMRISE_P3_CLAIMS=1`; absent is today's response, byte for byte.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) enrollment: Option<EnrollmentEnvelope>,
    /// T4: the workspace's mesh broker record, so a device enrolled into a TLS workspace needs no
    /// per-device pin flag. Absent when the workspace has no record - never null.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) mesh: Option<StoredMesh>,
}

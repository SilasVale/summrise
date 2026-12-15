//! The control wire shapes and the small shared helpers: request DTOs, response DTOs, the
//! canonical device-id audit spelling, the bounded short id and the unknown-device refusal.
//!
//! The DTO fields are the console's: a page or client that read the console route reads the
//! product route unchanged. Fields that only the console's live channels or its audit window
//! could fill are omitted (the console's own shape already skipped them when absent).

use serde::{Deserialize, Serialize};
use summrise_protocol::enrollment::EnrollmentEnvelope;
use summrise_protocol::SubkeyCertificate;

use crate::codes::EnrollmentStatus;
use crate::devices::Device;
use crate::workspace::StoredMesh;

use super::error::ApiError;

/// A device id as the audit records it: canonical lowercase hex, or absent when the caller named
/// something that is not a 32-byte id at all. The audit is not a place for an arbitrary string.
pub fn audit_device_id(presented: &str) -> Option<String> {
    crate::hex::decode_32(presented).map(|bytes| crate::hex::encode(&bytes))
}

/// The bounded short spelling of a device id a refusal sentence may name: the first 12
/// characters, with `…` when the id is longer.
pub fn short_device_id(device_id: &str) -> String {
    let mut chars = device_id.chars();
    let short: String = chars.by_ref().take(12).collect();
    if chars.next().is_some() {
        format!("{short}…")
    } else {
        short
    }
}

/// The 404 for a door that names no machine in this workspace: a wrong id, not a credential
/// problem. The message names the short id only, never a workspace.
pub fn unknown_device(device_id: &str) -> ApiError {
    ApiError::not_found("unknown_device").saying(format!(
        "there is no machine {} in this console's fleet; check the id on the Machines page",
        short_device_id(device_id)
    ))
}

/// `POST /enroll`: the code, its expiry, and the live capacity facts flattened beside them.
#[derive(Serialize)]
pub struct EnrollResponse {
    pub code: String,
    pub expires_at_ms: u64,
    #[serde(flatten)]
    pub status: EnrollmentStatus,
}

/// The body of `POST /devices`: a device proving possession of a key and a one-time code.
#[derive(Deserialize)]
pub struct RegisterDevice {
    pub id: String,
    pub public_key: String,
    /// The one-time code the operator minted; spent by this registration.
    pub code: String,
    /// The device's clock when it signed, in Unix milliseconds.
    pub ts_ms: u64,
    /// The Ed25519 signature over `register\n{id}\n{code}\n{ts_ms}`, in hex.
    pub signature: String,
    /// An optional display name. It is not covered by the signature; it is presentation only.
    #[serde(default)]
    pub name: Option<String>,
}

/// The answer of `POST /devices`: the device row, the one-time channel token and the enrollment
/// credential, its subkey certificate and the workspace mesh record — always emitted (M3b
/// removed the staging flag; the optional wire members stay `skip_serializing_if` for absent
/// optional facts only).
#[derive(Serialize)]
pub struct RegisterResponse {
    #[serde(flatten)]
    pub device: Device,
    /// The channel token. Returned once, never again; the registry keeps only its hash.
    pub token: String,
    /// The signed `(workspace, node, peer key)` credential.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enrollment: Option<EnrollmentEnvelope>,
    /// The epoch subkey certificate the credential above chains to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subkey: Option<SubkeyCertificate>,
    /// The workspace's mesh broker record, so a device enrolled into a TLS workspace needs no
    /// per-device pin flag. Absent when the workspace has no record — never null.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh: Option<StoredMesh>,
}

/// The body of `POST /fleet/:id/name`: the label, or `null` to clear it.
#[derive(Deserialize)]
pub struct RenameDevice {
    pub name: Option<String>,
}

/// The body of `POST /grants`: what the operator asks the hub to sign for one device.
#[derive(Deserialize)]
pub struct CreateGrant {
    pub device_id: String,
    pub tools: Vec<String>,
    pub expires_in_s: u64,
    /// The operator's explicit consent to destructive tools. Absent means `false`: consent is a
    /// deliberate `true`, never a default.
    #[serde(default)]
    pub allow_destructive: bool,
}

/// The body of `POST /tokens`: one device or an explicit list, a fixed tool set and consent.
#[derive(Deserialize)]
pub struct CreateToken {
    pub name: String,
    /// One device, for the per-device endpoint. Exactly one of this and `device_ids` is required.
    #[serde(default)]
    pub device_id: Option<String>,
    /// Several devices, for the aggregate endpoint. Exactly one of this and `device_id` is required.
    #[serde(default)]
    pub device_ids: Option<Vec<String>>,
    pub tools: Vec<String>,
    /// The operator's explicit consent to destructive tools under this token. Absent means
    /// `false`: consent is a deliberate `true`, never a default.
    #[serde(default)]
    pub allow_destructive: bool,
    /// The optional lifetime in seconds. Absent (or `null`) means the token never expires.
    #[serde(default)]
    pub expires_in_s: Option<u64>,
}

/// The answer of a token create or rotate: the public facts plus the one and only copy of the
/// secret a client gets.
#[derive(Serialize)]
pub struct CreatedToken {
    #[serde(flatten)]
    pub meta: crate::tokens::TokenMeta,
    /// The plaintext token. Shown once; the store keeps only its SHA-256.
    pub token: String,
}

/// One tool as `GET /tools` serves it: the static registry entry, never a device's live list.
#[derive(Serialize)]
pub struct ToolView {
    pub name: &'static str,
    pub destructive: bool,
    pub description: &'static str,
}

/// The body of `POST /workspace/policy`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetPolicy {
    pub policy: String,
}

/// The body of `POST /workspace/grants` and `/workspace/grants/revoke`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceGrant {
    pub device_id: String,
}

/// The body of `POST /workspace/services` and `/workspace/services/revoke`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceAclRequest {
    pub device_id: String,
    pub service: String,
}

/// The body of `POST /workspace/shares`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShareRequest {
    pub peer: String,
    pub device_id: String,
    pub service: String,
}

/// The body of `POST /workspace/shares/revoke`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShareRevokeRequest {
    pub id: String,
}

/// The body of `POST /workspace/mesh`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetMesh {
    pub broker: String,
    #[serde(default)]
    pub pins: Vec<String>,
}

/// The body of `POST /members/join-codes`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IssueJoinCode {
    pub role: String,
}

/// The body of `POST /members/:id/role`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetMemberRole {
    pub role: String,
}

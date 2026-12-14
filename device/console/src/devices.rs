//! The device registry.
//!
//! A device's id **is** the hex of its Ed25519 public key — self-certifying, as in the mesh. That
//! proves *what* the key is, not *who may register it*, so registration is bound by two more things:
//! a one-time enrollment code minted by the operator, and a signature by the key over
//! `register\n{id}\n{code}\n{ts_ms}`. The proof is checked in `http`; this module stores the result.
//!
//! Registration also issues the token the device presents on its channel. Only the token's SHA-256
//! is persisted, so the registry file (and a copy of it) never contains a usable credential.
//!
//! The file is `<data>/devices.json`, written whole through a temporary file and a rename so a crash
//! leaves either the previous registry or the new one, never a half-written list. A C1-era file with
//! no `token_hash` still loads; such a device simply cannot open a channel until it registers again.
//!
//! Every row now carries the id of the workspace that owns it. A pre-ownership file has no `owner`
//! key: `load` adopts all such rows into the single local workspace once and rewrites the whole file
//! atomically, with no backup and no reclassification of a row that already has an owner. The map is
//! keyed by (owner, id) so two workspaces can hold the same device id without either seeing or
//! overwriting the other's row.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::workspace::WorkspaceId;

mod keys;
mod registry;

pub(crate) use keys::verifying_key;

/// The registry's file name under the data directory.
const REGISTRY_FILE: &str = "devices.json";

/// One registered device.
///
/// `owner` is the workspace this row belongs to. It is filled from a caller's `WorkspaceId` on every
/// path — the legacy wrappers use the local workspace resolved at `load`. The stored form puts it on
/// disk as hex; it is not part of the public JSON shape of a `Device`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Device {
    /// The device's id: the lowercase hex of `public_key`.
    pub id: String,
    /// The 32-byte Ed25519 public key, in hex.
    pub public_key: String,
    /// The name the device registered, if it gave one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// When the device first registered, in Unix milliseconds.
    pub registered_at_ms: u64,
    /// When the console last accepted this device's channel, in Unix milliseconds.
    ///
    /// A channel opening is not a frame. Presence (`/fleet`'s `online`) and the moment the page
    /// calls "seen" come from the live channel's last frame, not from this persisted connect time.
    pub last_seen_ms: u64,
    /// The last version the device announced on its channel, remembered across console restarts.
    ///
    /// The channel knows the *live* version; this is the fallback that keeps an offline device from
    /// reading "no version" after the console is restarted — exactly when the operator is looking at
    /// a machine that is down and wants to know what it was running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_version: Option<String>,
    /// The workspace this registration belongs to.
    #[serde(skip)]
    pub(crate) owner: WorkspaceId,
}

/// One device as it is stored: the public facts, its owner's hex id and the hash of its channel token.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredDevice {
    id: String,
    public_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    registered_at_ms: u64,
    last_seen_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_version: Option<String>,
    /// Hex of the owning workspace. `None` in a pre-ownership file, adopted once at load time.
    #[serde(default)]
    owner: Option<String>,
    /// SHA-256 of the device token, in hex. Absent for a device that registered before tokens
    /// existed (C1); such a device has to register again to use the channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    token_hash: Option<String>,
}

impl StoredDevice {
    /// The typed view of this row for `workspace`. Renamed/listed rows are always built with the
    /// caller's id, so a foreign row can never report someone else's owner to its own workspace.
    fn device_for(&self, workspace: &WorkspaceId) -> Device {
        Device {
            id: self.id.clone(),
            public_key: self.public_key.clone(),
            name: self.name.clone(),
            registered_at_ms: self.registered_at_ms,
            last_seen_ms: self.last_seen_ms,
            last_version: self.last_version.clone(),
            owner: *workspace,
        }
    }

    fn from_device(device: &Device, token_hash: Option<String>) -> Self {
        Self {
            id: device.id.clone(),
            public_key: device.public_key.clone(),
            name: device.name.clone(),
            registered_at_ms: device.registered_at_ms,
            last_seen_ms: device.last_seen_ms,
            last_version: device.last_version.clone(),
            owner: Some(device.owner.as_hex()),
            token_hash,
        }
    }
}

/// A stored row and its typed in-memory view. The view is what the old `get` hands out by reference;
/// it is re-typed from the stored hex whenever a workspace asks for a list.
#[derive(Clone)]
struct Row {
    stored: StoredDevice,
    device: Device,
}

/// Why a registration or a cross-workspace mutation was refused.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RegisterError {
    /// `public_key` is not 32 bytes of valid Ed25519 key material.
    InvalidPublicKey,
    /// `id` is not the hex of `public_key`.
    IdMismatch,
    /// The stored registry disagrees with itself about this id.
    Conflict,
    /// The registry could not be written; the in-memory list is unchanged.
    Storage,
    /// The named row belongs to another workspace. The payload is a wire denial code only — never
    /// an id, a path or a workspace.
    WorkspaceDenied(&'static str),
}

/// The in-memory registry and the file it is persisted to.
pub(crate) struct DeviceRegistry {
    path: PathBuf,
    /// The local workspace resolved at load time; every legacy wrapper uses this as its owner.
    local: WorkspaceId,
    /// Keyed by (owner hex, device id) so two workspaces can hold the same id independently.
    devices: BTreeMap<(String, String), Row>,
}

#[cfg(test)]
mod tests;

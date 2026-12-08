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
use std::path::{Path, PathBuf};

use ed25519_dalek::VerifyingKey;
use serde::{Deserialize, Serialize};

use crate::auth::constant_time_eq;
use crate::config::{self, StartupError};
use crate::hex;
use crate::store;
use crate::workspace::{Workspace, WorkspaceId, WS_DEVICE_DENIED};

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

impl DeviceRegistry {
    /// Load `<data>/devices.json`, adopting ownerless rows into the local workspace once.
    pub(crate) fn load(data: &Path) -> Result<DeviceRegistry, StartupError> {
        store::create_data_dir(data).map_err(|source| StartupError::DataDirectory {
            path: data.to_path_buf(),
            source,
        })?;

        // Resolve at load time, never from a cached id carried across a possible re-mint.
        let local = Workspace::local(data)?.id;
        let local_hex = local.as_hex();

        let path = data.join(REGISTRY_FILE);
        config::check_private_file("device registry", &path)?;
        let read = store::read_json_with_backup::<Vec<StoredDevice>>(&path).map_err(|reason| {
            StartupError::Registry {
                path: path.clone(),
                reason,
            }
        })?;
        let list: Vec<StoredDevice> = match read {
            Some((list, from_backup)) => {
                if from_backup {
                    eprintln!(
                        "summrise-console: {} was unusable; the registry was read from its backup",
                        path.display()
                    );
                }
                list
            }
            None => Vec::new(),
        };

        let mut devices = BTreeMap::new();
        let mut adopted = false;
        for mut stored in list {
            validate(&stored).map_err(|reason| StartupError::Registry {
                path: path.clone(),
                reason,
            })?;
            if stored.owner.is_none() {
                stored.owner = Some(local_hex.clone());
                adopted = true;
            }
            let owner = stored.owner.clone().expect("set above");
            let key = (owner, stored.id.clone());
            if devices
                .insert(
                    key,
                    Row {
                        device: stored.device_for(&local),
                        stored,
                    },
                )
                .is_some()
            {
                return Err(StartupError::Registry {
                    path: path.clone(),
                    reason: "the same id appears twice".to_owned(),
                });
            }
        }

        let registry = DeviceRegistry {
            path,
            local,
            devices,
        };
        if adopted {
            // One-time migration. Persist *every* row, including ones already owned elsewhere: a
            // locally-filtered rewrite would silently drop them. No `.bak` — a migration must not
            // leave a second, ownerless copy of the registry on disk.
            registry
                .persist_without_backup()
                .map_err(|source| StartupError::Registry {
                    path: registry.path.clone(),
                    reason: format!(
                        "cannot adopt legacy devices into the local workspace: {source}"
                    ),
                })?;
        }
        Ok(registry)
    }

    /// Store a device owned by `workspace`. The same id under another workspace is a different row
    /// and is left alone. Writes precede the in-memory swap, so a failed write changes nothing.
    fn insert_for(
        &mut self,
        mut device: Device,
        token_hash: Option<String>,
        workspace: &WorkspaceId,
    ) -> Result<(), RegisterError> {
        let key = parse_public_key(&device.public_key).ok_or(RegisterError::InvalidPublicKey)?;
        let presented = hex::decode_32(&device.id).ok_or(RegisterError::IdMismatch)?;
        if presented != key {
            return Err(RegisterError::IdMismatch);
        }

        let canonical = hex::encode(&key);
        let row_key = (workspace.as_hex(), canonical.clone());
        let token_hash = match self.devices.get(&row_key) {
            Some(existing) => {
                if existing.stored.public_key != canonical {
                    return Err(RegisterError::Conflict);
                }
                token_hash.or_else(|| existing.stored.token_hash.clone())
            }
            None => token_hash,
        };

        device.id = canonical.clone();
        device.public_key = canonical;
        device.owner = *workspace;
        let mut next = self.devices.clone();
        next.insert(
            row_key,
            Row {
                device: device.clone(),
                stored: StoredDevice::from_device(&device, token_hash),
            },
        );
        self.persist(&next).map_err(|_| RegisterError::Storage)?;
        self.devices = next;
        Ok(())
    }

    /// Whether this id is registered to a workspace other than `workspace`. Used only to answer a
    /// mutation with the denial code; it never reveals which workspace or any of its content.
    fn owned_elsewhere(&self, id: &str, workspace: &WorkspaceId) -> bool {
        let owner = workspace.as_hex();
        self.devices
            .keys()
            .any(|(row_owner, row_id)| row_id == id && row_owner != &owner)
    }

    /// Register a fully described device into `workspace`, returning no content. Re-registering an
    /// id already owned by `workspace` refreshes it; another workspace's row with the same id is
    /// untouched. The token hash is not part of `Device`, so a row created this way must be given a
    /// token through the original `register` path to open a channel.
    ///
    /// Task 8's enrollment handler keeps `register` instead: this method stores no token hash, so a
    /// device created only here could never open its channel (Task 3 M3 hand-off). The ownership
    /// tests still exercise it, so silence `dead_code` here rather than widen the allow to the
    /// whole registry.
    #[allow(dead_code)]
    pub(crate) fn register_for(
        &mut self,
        device: Device,
        workspace: &WorkspaceId,
    ) -> Result<(), RegisterError> {
        self.insert_for(device, None, workspace)
    }

    /// Register a key and its channel token in the local workspace, or record a known key again.
    /// The write happens before the in-memory list is replaced, so a failed write leaves the
    /// registry serving exactly what is still on disk.
    pub(crate) fn register(
        &mut self,
        id: &str,
        public_key: &str,
        name: Option<String>,
        token: &[u8; 32],
        now_ms: u64,
    ) -> Result<Device, RegisterError> {
        let key = parse_public_key(public_key).ok_or(RegisterError::InvalidPublicKey)?;
        let presented_id = hex::decode_32(id).ok_or(RegisterError::IdMismatch)?;
        if presented_id != key {
            return Err(RegisterError::IdMismatch);
        }

        let canonical = hex::encode(&key);
        let row_key = (self.local.as_hex(), canonical.clone());
        let device = match self.devices.get(&row_key) {
            Some(existing) => Device {
                id: canonical.clone(),
                public_key: canonical,
                name: name.or_else(|| existing.stored.name.clone()),
                registered_at_ms: existing.stored.registered_at_ms,
                last_seen_ms: now_ms,
                last_version: existing.stored.last_version.clone(),
                owner: self.local,
            },
            None => Device {
                id: canonical.clone(),
                public_key: canonical,
                name,
                registered_at_ms: now_ms,
                last_seen_ms: now_ms,
                last_version: None,
                owner: self.local,
            },
        };

        let workspace = self.local;
        self.insert_for(device.clone(), Some(hash_token(token)), &workspace)?;
        Ok(device)
    }

    /// Forget `id` in `workspace`. A foreign id is answered with the denial code and left on disk;
    /// `false` means no such device in either workspace.
    pub(crate) fn remove_for(
        &mut self,
        id: &str,
        workspace: &WorkspaceId,
    ) -> Result<bool, RegisterError> {
        let row_key = (workspace.as_hex(), id.to_owned());
        if !self.devices.contains_key(&row_key) {
            if self.owned_elsewhere(id, workspace) {
                return Err(RegisterError::WorkspaceDenied(WS_DEVICE_DENIED));
            }
            return Ok(false);
        }
        let mut next = self.devices.clone();
        next.remove(&row_key);
        self.persist(&next).map_err(|_| RegisterError::Storage)?;
        self.devices = next;
        Ok(true)
    }

    /// The legacy wrapper: forget the device in the local workspace only.
    #[allow(dead_code)] // legacy local-workspace wrapper
    pub(crate) fn remove(&mut self, id: &str) -> Result<bool, RegisterError> {
        let workspace = self.local;
        self.remove_for(id, &workspace)
    }

    /// Name a device in `workspace`, or clear its name. A foreign id is answered with the denial
    /// code and is never changed; `Ok(None)` means no such device in either workspace.
    pub(crate) fn rename_for(
        &mut self,
        id: &str,
        name: Option<String>,
        workspace: &WorkspaceId,
    ) -> Result<Option<Device>, RegisterError> {
        let row_key = (workspace.as_hex(), id.to_owned());
        let Some(existing) = self.devices.get(&row_key).cloned() else {
            if self.owned_elsewhere(id, workspace) {
                return Err(RegisterError::WorkspaceDenied(WS_DEVICE_DENIED));
            }
            return Ok(None);
        };
        let mut updated = existing.stored.device_for(workspace);
        updated.name = name;
        let mut next = self.devices.clone();
        next.insert(
            row_key,
            Row {
                device: updated.clone(),
                stored: StoredDevice::from_device(&updated, existing.stored.token_hash),
            },
        );
        self.persist(&next).map_err(|_| RegisterError::Storage)?;
        self.devices = next;
        Ok(Some(updated))
    }

    /// The legacy wrapper: name a device in the local workspace.
    #[allow(dead_code)] // legacy local-workspace wrapper
    pub(crate) fn rename(
        &mut self,
        id: &str,
        name: Option<String>,
    ) -> Result<Option<Device>, RegisterError> {
        let workspace = self.local;
        self.rename_for(id, name, &workspace)
    }

    /// Every device in `workspace`, ordered by id. Only the returned view is filtered — the whole
    /// registry is what `persist` writes, so a local read or edit never drops a foreign row.
    pub(crate) fn list_for(&self, workspace: &WorkspaceId) -> Vec<Device> {
        let owner = workspace.as_hex();
        self.devices
            .iter()
            .filter(|((row_owner, _), _)| row_owner == &owner)
            .map(|(_, row)| row.stored.device_for(workspace))
            .collect()
    }

    /// The legacy wrapper: every device in the local workspace.
    pub(crate) fn list(&self) -> Vec<Device> {
        self.list_for(&self.local)
    }

    /// One device's record in `workspace`, by id. A foreign id is indistinguishable from a missing
    /// one: there is no error channel here, only `None`.
    pub(crate) fn get_for(&self, id: &str, workspace: &WorkspaceId) -> Option<&Device> {
        self.devices
            .get(&(workspace.as_hex(), id.to_owned()))
            .map(|row| &row.device)
    }

    /// The legacy wrapper: one device in the local workspace.
    pub(crate) fn get(&self, id: &str) -> Option<&Device> {
        self.get_for(id, &self.local)
    }

    /// Remember the version a device in the local workspace announced, when it differs from the
    /// stored value. Persisted like a rename, but the whole map is written so foreign rows survive.
    pub(crate) fn record_version(&mut self, id: &str, version: &str) -> Result<(), RegisterError> {
        let row_key = (self.local.as_hex(), id.to_owned());
        let Some(existing) = self.devices.get(&row_key).cloned() else {
            return Ok(());
        };
        if existing.stored.last_version.as_deref() == Some(version) {
            return Ok(());
        }
        let mut updated = existing.stored.device_for(&self.local);
        updated.last_version = Some(version.to_owned());
        let stored = StoredDevice::from_device(&updated, existing.stored.token_hash);
        let mut next = self.devices.clone();
        next.insert(
            row_key,
            Row {
                device: updated,
                stored,
            },
        );
        self.persist(&next).map_err(|_| RegisterError::Storage)?;
        self.devices = next;
        Ok(())
    }

    /// Record a local channel open in memory only: the file keeps the registration time.
    pub(crate) fn touch(&mut self, id: &str, now_ms: u64) {
        let row_key = (self.local.as_hex(), id.to_owned());
        if let Some(row) = self.devices.get_mut(&row_key) {
            row.device.last_seen_ms = now_ms;
            row.stored.last_seen_ms = now_ms;
        }
    }

    /// How many devices are registered in the local workspace.
    pub(crate) fn len(&self) -> usize {
        let owner = self.local.as_hex();
        self.devices
            .keys()
            .filter(|(row_owner, _)| row_owner == &owner)
            .count()
    }

    /// Whether a device is registered in the local workspace under this id.
    #[allow(dead_code)] // legacy local-workspace wrapper
    pub(crate) fn contains(&self, id: &str) -> bool {
        self.devices
            .contains_key(&(self.local.as_hex(), id.to_owned()))
    }

    /// Whether `token` is the channel token issued for `id` in `workspace`. A foreign id gets the
    /// same answer as a missing one: `false`, with no content and no code.
    pub(crate) fn verify_token_for(
        &self,
        id: &str,
        token: &[u8; 32],
        workspace: &WorkspaceId,
    ) -> bool {
        let Some(row) = self.devices.get(&(workspace.as_hex(), id.to_owned())) else {
            return false;
        };
        let Some(expected) = row.stored.token_hash.as_deref() else {
            return false;
        };
        constant_time_eq(hash_token(token).as_bytes(), expected.as_bytes())
    }

    /// The legacy wrapper: verify a token against the local workspace's device.
    #[allow(dead_code)] // legacy local-workspace wrapper
    pub(crate) fn verify_token(&self, id: &str, token: &[u8; 32]) -> bool {
        self.verify_token_for(id, token, &self.local)
    }
}

impl DeviceRegistry {
    /// Write every row, including rows owned by other workspaces. Filtering belongs to the read
    /// path only: a local rename or removal must never rewrite a foreign row out of the file.
    fn persist(&self, devices: &BTreeMap<(String, String), Row>) -> std::io::Result<()> {
        let list: Vec<&StoredDevice> = devices.values().map(|row| &row.stored).collect();
        // The backup is a recovery copy of the **current** registry, never a history: a removed
        // device must not reappear when the primary is lost and the backup is read.
        store::write_json_atomic_mirrored(&self.path, &list)
    }

    /// The one-time adoption write: atomic and 0600 through the same helper, but with no `.bak`
    /// left behind that could keep the ownerless form alive.
    fn persist_without_backup(&self) -> std::io::Result<()> {
        let list: Vec<&StoredDevice> = self.devices.values().map(|row| &row.stored).collect();
        store::write_json_atomic_without_backup(&self.path, &list)
    }
}

/// The verifying half of a device key, or `None` if the hex is not a valid Ed25519 point.
pub(crate) fn verifying_key(public_key: &str) -> Option<VerifyingKey> {
    let raw = hex::decode_32(public_key)?;
    VerifyingKey::from_bytes(&raw).ok()
}

fn parse_public_key(public_key: &str) -> Option<[u8; 32]> {
    Some(verifying_key(public_key)?.to_bytes())
}

fn hash_token(token: &[u8; 32]) -> String {
    crate::hash::sha256_hex(token)
}

fn validate(stored: &StoredDevice) -> Result<(), String> {
    let key = parse_public_key(&stored.public_key)
        .ok_or_else(|| format!("device '{}' has an invalid public key", stored.id))?;
    if hex::decode_32(&stored.id) != Some(key) {
        return Err(format!("device '{}' is not its public key", stored.id));
    }
    if let Some(token_hash) = &stored.token_hash {
        if hex::decode_32(token_hash).is_none() {
            return Err(format!("device '{}' has an invalid token hash", stored.id));
        }
    }
    if let Some(owner) = &stored.owner {
        if owner.len() != 32 || !owner.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!("device '{}' has an invalid owner", stored.id));
        }
    }
    Ok(())
}

#[cfg(test)]
mod remove_tests {
    use super::*;

    /// Revocation is a fact on disk: a console that restarts must not admit a device the operator
    /// removed, and removing one that is not there is a no-op, not an error.
    #[test]
    fn a_removed_device_is_gone_from_memory_and_from_the_file() {
        let dir = std::env::temp_dir().join(format!("summrise-remove-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mut registry = DeviceRegistry::load(&dir).expect("an empty registry loads");
        let key = ed25519_dalek::SigningKey::from_bytes(&[8u8; 32]);
        let id = hex::encode(&key.verifying_key().to_bytes());
        registry
            .register(&id, &id, None, &[3u8; 32], 1_000)
            .expect("the device registers");

        assert!(registry.remove(&id).expect("the write succeeds"));
        assert!(DeviceRegistry::load(&dir)
            .expect("the registry reloads")
            .list()
            .is_empty());
        assert!(!registry.remove(&id).expect("a second removal is a no-op"));

        // The recovery copy is the current registry, not the pre-removal one: losing the primary
        // must not resurrect the revoked device.
        let backup = store::backup_path(&dir.join(REGISTRY_FILE));
        assert!(
            !std::fs::read_to_string(&backup)
                .unwrap_or_default()
                .contains(&id),
            "the backup does not name the removed device"
        );
        std::fs::remove_file(dir.join(REGISTRY_FILE)).expect("the primary is lost");
        assert!(
            DeviceRegistry::load(&dir)
                .expect("the backup recovers an empty registry")
                .list()
                .is_empty(),
            "a lost primary recovered from the backup does not admit the removed device"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The version an offline device last announced survives a console restart: the channel's answer
    /// is memory, and the registry is the file.
    #[test]
    fn the_last_announced_version_survives_a_reload() {
        let dir = std::env::temp_dir().join(format!("summrise-version-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mut registry = DeviceRegistry::load(&dir).expect("an empty registry loads");
        let key = ed25519_dalek::SigningKey::from_bytes(&[8u8; 32]);
        let public = hex::encode(&key.verifying_key().to_bytes());
        registry
            .register(&public, &public, None, &[9u8; 32], 1_000)
            .expect("the device registers");

        registry
            .record_version(&public, "0.3.133")
            .expect("the write succeeds");
        assert_eq!(
            DeviceRegistry::load(&dir)
                .expect("the registry reloads")
                .list()[0]
                .last_version
                .as_deref(),
            Some("0.3.133"),
            "the version is on disk, where an offline device is read from"
        );

        // A second record of the same version is not a write, and an unknown device is not created.
        registry
            .record_version(&public, "0.3.133")
            .expect("no second write");
        let unknown = "00".repeat(32);
        registry
            .record_version(&unknown, "9.9.9")
            .expect("an unknown device is not an error");
        assert_eq!(
            DeviceRegistry::load(&dir).expect("still one device").len(),
            1
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod rename_tests {
    use super::*;

    /// The operator's label is the console's fact: it persists, it can be cleared, and clearing it
    /// lets the announced name show through again.
    #[test]
    fn a_device_can_be_named_and_unnamed() {
        let dir = std::env::temp_dir().join(format!("summrise-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mut registry = DeviceRegistry::load(&dir).expect("an empty registry loads");
        let key = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
        let public = hex::encode(&key.verifying_key().to_bytes());
        let id = public.clone();
        registry
            .register(&id, &public, None, &[9u8; 32], 1_000)
            .expect("the device registers");

        let renamed = registry
            .rename(&id, Some("studio".to_owned()))
            .expect("the write succeeds")
            .expect("the device exists");
        assert_eq!(renamed.name.as_deref(), Some("studio"));
        assert_eq!(
            DeviceRegistry::load(&dir)
                .expect("the registry reloads")
                .list()[0]
                .name
                .as_deref(),
            Some("studio"),
            "the label is on disk, not only in memory"
        );

        let cleared = registry
            .rename(&id, None)
            .expect("the write succeeds")
            .expect("the device exists");
        assert_eq!(cleared.name, None);
        assert_eq!(
            registry
                .rename("00".repeat(32).as_str(), Some("x".to_owned()))
                .expect("no write"),
            None,
            "an unknown device is not created by a rename"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod ownership_tests {
    use super::*;
    use crate::workspace::Workspace;
    use ed25519_dalek::SigningKey;

    fn tempdir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("summrise-dev-own-{}-{}", std::process::id(), tag));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// The on-disk row written by versions before ownership existed: no `owner` key at all.
    fn legacy_row(seed: u8, name: &str) -> serde_json::Value {
        let key = SigningKey::from_bytes(&[seed; 32]);
        let public = hex::encode(&key.verifying_key().to_bytes());
        serde_json::json!({
            "id": public,
            "public_key": public,
            "name": name,
            "registered_at_ms": 1_000,
            "last_seen_ms": 2_000,
            "token_hash": hex::encode(&[7u8; 32]),
        })
    }

    fn id_for(seed: u8) -> String {
        let key = SigningKey::from_bytes(&[seed; 32]);
        hex::encode(&key.verifying_key().to_bytes())
    }

    fn device_for(seed: u8, owner: WorkspaceId) -> Device {
        let id = id_for(seed);
        Device {
            id: id.clone(),
            public_key: id,
            name: None,
            registered_at_ms: 1_000,
            last_seen_ms: 1_000,
            last_version: None,
            owner,
        }
    }

    #[test]
    fn a_legacy_device_file_is_adopted_into_the_local_workspace() {
        let dir = tempdir("legacy");
        let local = Workspace::local(&dir).expect("local workspace").id;
        let id = id_for(8);
        let file = dir.join(REGISTRY_FILE);
        let rows = vec![legacy_row(8, "legacy-machine")];
        std::fs::write(&file, serde_json::to_vec(&rows).expect("serialize"))
            .expect("a pre-change devices.json");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600))
                .expect("a private registry file");
        }

        let registry = DeviceRegistry::load(&dir).expect("a legacy file loads");
        assert_eq!(registry.len(), 1, "nothing is dropped");
        let device = registry.get(&id).expect("the device survives");
        assert_eq!(
            device.owner, local,
            "the legacy row is adopted into the local id"
        );
        assert_eq!(
            registry.list_for(&local).len(),
            1,
            "the adopted device is listed for the local workspace"
        );

        let owner_hex = local.as_hex();
        let on_disk: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).expect("read")).expect("valid json");
        assert_eq!(
            on_disk[0]["owner"].as_str(),
            Some(owner_hex.as_str()),
            "the owner is persisted as hex"
        );
        assert!(
            !dir.join("devices.json.bak").exists(),
            "the one-time adoption leaves no backup"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "the rewritten registry stays private");
        }

        let rewritten = std::fs::read(&file).expect("the rewritten bytes");
        let second = DeviceRegistry::load(&dir).expect("a second load");
        assert_eq!(second.list().len(), 1, "the adopted device is still there");
        assert_eq!(
            std::fs::read(&file).expect("read again"),
            rewritten,
            "a second load does not rewrite an already-adopted file"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_a_device_cannot_be_listed_got_renamed_or_removed_by_b() {
        let dir = tempdir("b-denied");
        let a = Workspace::local(&dir).expect("local workspace").id;
        let b = Workspace::fixture(2).id;
        assert_ne!(a, b, "the two workspaces are distinct");
        let mut registry = DeviceRegistry::load(&dir).expect("registry");
        let id = id_for(9);
        registry
            .register(&id, &id, None, &[3u8; 32], 1_000)
            .expect("registered under A");

        assert!(registry.list_for(&b).is_empty(), "B cannot list A's device");
        assert_eq!(
            registry.rename_for(&id, Some("taken".to_owned()), &b),
            Err(RegisterError::WorkspaceDenied(WS_DEVICE_DENIED)),
            "B cannot rename A's device"
        );
        assert_eq!(
            registry.remove_for(&id, &b),
            Err(RegisterError::WorkspaceDenied(WS_DEVICE_DENIED)),
            "B cannot remove A's device"
        );

        assert_eq!(registry.list_for(&a).len(), 1, "A still has its device");
        assert_eq!(
            registry
                .get_for(&id, &a)
                .expect("A can still read its device")
                .name,
            None,
            "B's rename never landed"
        );
        let reloaded = DeviceRegistry::load(&dir).expect("reload");
        assert_eq!(reloaded.list().len(), 1, "A's device is still on disk");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn b_cannot_verify_as_device_owned_by_a() {
        let dir = tempdir("verify");
        let a = Workspace::local(&dir).expect("local workspace").id;
        let b = Workspace::fixture(3).id;
        assert_ne!(a, b, "the two workspaces are distinct");
        let mut registry = DeviceRegistry::load(&dir).expect("registry");
        let id = id_for(10);
        let token = [4u8; 32];
        registry
            .register(&id, &id, None, &token, 1_000)
            .expect("registered under A");

        assert!(
            registry.verify_token_for(&id, &token, &a),
            "A's own token verifies for A"
        );
        assert!(
            !registry.verify_token_for(&id, &token, &b),
            "B cannot verify A's device token"
        );
        assert!(
            registry.verify_token(&id, &token),
            "the old wrapper still verifies for the local workspace"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn two_workspaces_can_hold_the_same_device_short_id_without_mixing() {
        let dir = tempdir("coexist");
        let a = Workspace::local(&dir).expect("local workspace").id;
        let b = Workspace::fixture(4).id;
        assert_ne!(a, b, "the two workspaces are distinct");
        let mut registry = DeviceRegistry::load(&dir).expect("registry");
        let id = id_for(11);

        registry
            .register(&id, &id, Some("a-name".to_owned()), &[1u8; 32], 1_000)
            .expect("A registers the device");
        registry
            .register_for(device_for(11, b), &b)
            .expect("B registers the same id in its own workspace");

        let a_list = registry.list_for(&a);
        let b_list = registry.list_for(&b);
        assert_eq!(a_list.len(), 1, "A sees only its own row");
        assert_eq!(b_list.len(), 1, "B sees only its own row");
        assert_eq!(a_list[0].owner, a, "A's row reports A");
        assert_eq!(b_list[0].owner, b, "B's row reports B");
        assert_eq!(registry.len(), 1, "the old wrapper counts only local rows");
        assert_eq!(
            registry
                .get_for(&id, &b)
                .expect("B can read its own row")
                .owner,
            b
        );

        // The M1 trap: a whole-file rewrite driven by A's filtered view must not drop B's row.
        registry
            .rename_for(&id, Some("a-only".to_owned()), &a)
            .expect("A renames its own row");
        let on_disk: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join(REGISTRY_FILE)).expect("read"))
                .expect("valid json");
        assert_eq!(
            on_disk.as_array().expect("an array").len(),
            2,
            "both rows survive A's whole-file rewrite"
        );
        let reloaded = DeviceRegistry::load(&dir).expect("reload");
        assert_eq!(reloaded.list_for(&a).len(), 1, "A's row survives reload");
        assert_eq!(reloaded.list_for(&b).len(), 1, "B's row survives reload");
        assert_eq!(
            reloaded.list_for(&a)[0].name.as_deref(),
            Some("a-only"),
            "A's rename persisted"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Workspace;
    use ed25519_dalek::SigningKey;

    fn tempdir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("summrise-dev-g4-{}-{}", std::process::id(), tag));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn identity(seed: u8) -> (SigningKey, String) {
        let key = SigningKey::from_bytes(&[seed; 32]);
        let public = hex::encode(&key.verifying_key().to_bytes());
        (key, public)
    }

    /// The credential is a triple: an id that is not the presented key's public key is refused
    /// before a row is written, so a row can never claim one node's id for another node's key.
    #[test]
    fn a_row_whose_id_is_not_its_key_is_refused_and_writes_nothing() {
        let dir = tempdir("mismatch");
        let workspace = Workspace::local(&dir).expect("a workspace").id;
        let mut registry = DeviceRegistry::load(&dir).expect("an empty registry loads");
        let (_, id) = identity(5);
        let (_, other_key) = identity(6);
        let row = Device {
            id: id.clone(),
            public_key: other_key,
            name: Some("claimed".to_owned()),
            registered_at_ms: 1_000,
            last_seen_ms: 1_000,
            last_version: None,
            owner: workspace,
        };
        assert_eq!(
            registry.register_for(row, &workspace),
            Err(RegisterError::IdMismatch),
            "an id that is not its key is refused"
        );
        assert!(
            registry.list_for(&workspace).is_empty(),
            "nothing was written"
        );
        assert!(
            !std::fs::read_to_string(dir.join(REGISTRY_FILE))
                .unwrap_or_default()
                .contains("claimed"),
            "no partial row reached the file"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The row lookup is keyed by (workspace, id): a token minted in A never verifies in B even
    /// when B's file physically holds A's row, and B's reads never see it.
    #[test]
    fn a_token_minted_in_a_never_verifies_in_b_even_with_a_copied_row() {
        let a_dir = tempdir("copy-a");
        let b_dir = tempdir("copy-b");
        let a = Workspace::local(&a_dir).expect("A's workspace").id;
        let b = Workspace::local(&b_dir).expect("B's workspace").id;
        assert_ne!(a, b, "the two workspaces are distinct");
        let mut registry_a = DeviceRegistry::load(&a_dir).expect("A's registry");
        let (_, id) = identity(7);
        let token = [9u8; 32];
        registry_a
            .register(&id, &id, Some("a-only".to_owned()), &token, 1_000)
            .expect("A registers the device");

        std::fs::copy(a_dir.join(REGISTRY_FILE), b_dir.join(REGISTRY_FILE))
            .expect("A's row is copied into B's store");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                b_dir.join(REGISTRY_FILE),
                std::fs::Permissions::from_mode(0o600),
            )
            .expect("a private registry file");
        }
        let registry_b = DeviceRegistry::load(&b_dir).expect("B loads A's row as foreign");

        assert!(
            !registry_b.verify_token_for(&id, &token, &b),
            "the copied row's token never verifies for B"
        );
        assert!(
            registry_b.get_for(&id, &b).is_none(),
            "B never reads A's row"
        );
        assert!(
            registry_b.list_for(&b).is_empty(),
            "B never lists A's device"
        );
        assert!(
            registry_b.verify_token_for(&id, &token, &a),
            "the same bytes verify only under the row's owner"
        );
        std::fs::remove_dir_all(&a_dir).ok();
        std::fs::remove_dir_all(&b_dir).ok();
    }

    /// The binding is the row's workspace, not the presented id: the same node id registered in
    /// A and B with distinct tokens verifies each token only in its own workspace. A workspace
    /// that holds neither row answers exactly as one that holds only the other's: `false`.
    #[test]
    fn a_token_is_valid_only_in_the_workspace_that_registered_it() {
        let a_dir = tempdir("bound-a");
        let b_dir = tempdir("bound-b");
        let a = Workspace::local(&a_dir).expect("A's workspace").id;
        let b = Workspace::local(&b_dir).expect("B's workspace").id;
        assert_ne!(a, b, "the two workspaces are distinct");
        let (_, id) = identity(8);
        let token_a = [0x11; 32];
        let token_b = [0x22; 32];

        // Each console registers the same node id in its own workspace with its own token.
        DeviceRegistry::load(&a_dir)
            .expect("A's registry")
            .register(&id, &id, None, &token_a, 1_000)
            .expect("A registers the node");
        DeviceRegistry::load(&b_dir)
            .expect("B's registry")
            .register(&id, &id, None, &token_b, 1_000)
            .expect("B registers the node");

        // A restore or a copied file leaves B's row in A's store too; the owner still decides.
        let mut rows: Vec<serde_json::Value> =
            serde_json::from_slice(&std::fs::read(a_dir.join(REGISTRY_FILE)).expect("A's rows"))
                .expect("A's rows are JSON");
        rows.extend(
            serde_json::from_slice::<Vec<serde_json::Value>>(
                &std::fs::read(b_dir.join(REGISTRY_FILE)).expect("B's rows"),
            )
            .expect("B's rows are JSON"),
        );
        std::fs::write(
            a_dir.join(REGISTRY_FILE),
            serde_json::to_vec(&rows).expect("the rows serialize"),
        )
        .expect("the merged rows are written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                a_dir.join(REGISTRY_FILE),
                std::fs::Permissions::from_mode(0o600),
            )
            .expect("a private registry file");
        }
        let registry = DeviceRegistry::load(&a_dir).expect("both rows load");

        assert!(
            registry.verify_token_for(&id, &token_a, &a),
            "A's token verifies in A"
        );
        assert!(
            registry.verify_token_for(&id, &token_b, &b),
            "B's token verifies in B"
        );
        assert!(
            !registry.verify_token_for(&id, &token_a, &b),
            "A's token never verifies in B"
        );
        assert!(
            !registry.verify_token_for(&id, &token_b, &a),
            "B's token never verifies in A"
        );

        // A foreign id is indistinguishable from a missing one: same `false`, no content.
        let (_, missing) = identity(9);
        for (workspace, foreign_token) in [(&a, &token_b), (&b, &token_a)] {
            assert_eq!(
                registry.verify_token_for(&id, foreign_token, workspace),
                registry.verify_token_for(&missing, foreign_token, workspace),
                "a foreign id answers exactly like a missing one in {workspace}"
            );
            assert!(!registry.verify_token_for(&id, foreign_token, workspace));
        }
        std::fs::remove_dir_all(&a_dir).ok();
        std::fs::remove_dir_all(&b_dir).ok();
    }
}

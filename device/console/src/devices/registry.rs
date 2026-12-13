//! The device registry's behavior: loading the file, the cross-workspace mutations, the reads
//! and the persistence they share.

use std::path::Path;

use crate::auth::constant_time_eq;
use crate::config::{self, StartupError};
use crate::hex;
use crate::store;
use crate::workspace::{Workspace, WorkspaceId, WS_DEVICE_DENIED};

use super::keys::{hash_token, parse_public_key, validate};
use super::*;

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

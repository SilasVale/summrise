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

use ed25519_dalek::VerifyingKey;
use serde::{Deserialize, Serialize};

use crate::hex;
use crate::workspace::WorkspaceId;

mod registry;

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
    use crate::store;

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
    use crate::workspace::WS_DEVICE_DENIED;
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

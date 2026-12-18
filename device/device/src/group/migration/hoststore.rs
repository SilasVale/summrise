//! Read-only view of an existing 2.2.0 host data directory.
//!
//! The export builder reads the same files the 2.2.0 group host uses and never writes them:
//! `<data>/control/group.json`, `<data>/control/workspace.json`, `<data>/control/devices.json`,
//! `<data>/control/tokens.json`, `<data>/identity.key` and (for evidence only)
//! `<data>/audit.db`. The old store's own open paths are not invoked: a missing or invalid file
//! is a named refusal here rather than a silent migration or a quarantine rewrite.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use summrise_control::store::tokens::{Token, TokenKind};
use summrise_control::store::workspace::model::StoredWorkspace;

use crate::group::store::{validate_doc, GroupDoc};

use super::error::{err, fail, Result};
use super::util::{self, device_name, encode_hex, is_id, is_workspace_id, sha256_hex};

/// The old host's control directory name under `<data>`.
pub const LEGACY_CONTROL_DIR: &str = "control";
/// The old group store file under the control directory.
pub const LEGACY_GROUP_FILE: &str = "group.json";
/// The old workspace store file under the control directory.
pub const LEGACY_WORKSPACE_FILE: &str = "workspace.json";
/// The old device registry file under the control directory.
pub const LEGACY_DEVICES_FILE: &str = "devices.json";
/// The old token store file under the control directory.
pub const LEGACY_TOKENS_FILE: &str = "tokens.json";
/// The device's mesh identity seed (also the old host identity).
pub const IDENTITY_FILE: &str = "identity.key";
/// The old host's audit index (read-only evidence).
pub const AUDIT_DB_FILE: &str = "audit.db";

/// One device row as `devices.json` stores it (fields not needed for migration are ignored).
#[derive(Clone, Debug, Deserialize)]
struct StoredDeviceRow {
    id: String,
    #[serde(default)]
    public_key: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    owner: Option<String>,
    #[serde(default)]
    token_hash: Option<String>,
}

/// One local device row, normalized for the bundle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostDevice {
    /// 64-hex device id (the public key).
    pub id: String,
    /// Display name, when stored and printable.
    pub name: Option<String>,
    /// 64-hex public key when the file carries it (must equal `id`).
    pub public_key: Option<String>,
    /// Whether the row carried a channel token hash (evidence; the hash itself is not copied).
    pub has_token_hash: bool,
}

/// Read-only digest of the old host audit index.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditDigest {
    /// File length in bytes.
    pub bytes: u64,
    /// SHA-256 of the file bytes, lowercase hex.
    pub sha256: String,
}

/// SHA-256 digests of the raw 2.2.0 source files the bundle was derived from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostFileDigests {
    /// `control/group.json` bytes.
    pub group_json_sha256: String,
    /// `control/workspace.json` bytes.
    pub workspace_json_sha256: String,
    /// `control/devices.json` bytes.
    pub devices_json_sha256: String,
    /// `control/tokens.json` bytes.
    pub tokens_json_sha256: String,
}

/// The 2.2.0 host facts the migration bundle is built from.
///
/// `StoredWorkspace` is the old control store's type and is not `Clone`/`Debug`; the migration
/// code only reads its `id` and `grant_epoch`.
pub struct HostStore {
    /// The **data directory** the store was read from (`<hub data>`).
    pub data_dir: PathBuf,
    /// The old control directory (`<data>/control`).
    pub control_dir: PathBuf,
    /// The validated 2.2.0 group document.
    pub group: GroupDoc,
    /// The 2.2.0 workspace document (`grant_epoch` is the migration epoch E).
    pub workspace: StoredWorkspace,
    /// Local-workspace device rows, sorted by id.
    pub devices: Vec<HostDevice>,
    /// Local-workspace token rows (file order preserved; the builder sorts its own output).
    pub tokens: Vec<Token>,
    /// Raw file digests for provenance.
    pub digests: HostFileDigests,
    /// Old audit index digest when the file is present.
    pub audit: Option<AuditDigest>,
    /// Device rows belonging to another workspace (ignored, counted for diagnostics).
    pub ignored_device_rows: usize,
    /// Token rows belonging to another workspace (ignored, counted for diagnostics).
    pub ignored_token_rows: usize,
}

impl HostStore {
    /// The old host's device id (equal to its mesh peer id in a valid store).
    pub fn host_device_id(&self) -> &str {
        &self.group.hub_device_id
    }

    /// Every admin device id recorded in the old `group.json`, sorted by id.
    pub fn legacy_admin_ids(&self) -> Vec<String> {
        let mut admins: Vec<String> = self
            .group
            .roles
            .iter()
            .filter(|(_, role)| matches!(role, crate::group::store::GroupRole::Admin))
            .map(|(id, _)| id.clone())
            .collect();
        admins.sort();
        admins
    }

    /// Find one local device row by id.
    pub fn device(&self, id: &str) -> Option<&HostDevice> {
        self.devices.iter().find(|device| device.id == id)
    }
}

fn read_raw(data_dir: &Path, relative: &str) -> Result<Vec<u8>> {
    let path = util::under(data_dir, relative);
    fs::read(&path).map_err(|error| {
        fail(
            "host_store_missing",
            format!(
                "cannot read the 2.2.0 host file {}: {error}",
                path.display()
            ),
        )
    })
}

/// Read and validate a 2.2.0 host data directory.
///
/// `audit_db` optionally overrides `<data>/audit.db`; a missing audit file is recorded as `None`
/// (the caller decides whether that is acceptable with `require_audit`). Nothing is written.
pub fn read_host_store(data_dir: &Path, audit_db: Option<&Path>) -> Result<HostStore> {
    let control_dir = data_dir.join(LEGACY_CONTROL_DIR);
    if !control_dir.is_dir() {
        return err(
            "host_store_missing",
            format!(
                "{} is not a 2.2.0 host data directory: {} is absent",
                data_dir.display(),
                control_dir.display()
            ),
        );
    }

    // ---- group.json ----
    let group_bytes = read_raw(data_dir, "control/group.json")?;
    let group: GroupDoc = serde_json::from_slice(&group_bytes).map_err(|error| {
        fail(
            "group_store_invalid",
            format!("control/group.json is not a 2.2.0 group document: {error}"),
        )
    })?;
    validate_doc(&group).map_err(|error| {
        fail(
            "group_store_invalid",
            format!("control/group.json fails 2.2.0 validation: {error}"),
        )
    })?;

    // ---- workspace.json ----
    let workspace_bytes = read_raw(data_dir, "control/workspace.json")?;
    let workspace: StoredWorkspace = serde_json::from_slice(&workspace_bytes).map_err(|error| {
        fail(
            "workspace_unreadable",
            format!("control/workspace.json is not a 2.2.0 workspace document: {error}"),
        )
    })?;
    if !is_workspace_id(&workspace.id) {
        return err(
            "workspace_unreadable",
            "control/workspace.json has no 32-hex workspace id",
        );
    }
    if workspace.grant_epoch == 0 {
        return err("invalid_epoch", "workspace grant_epoch must be >= 1");
    }
    if let Some(hub) = workspace.hub.as_deref() {
        if hub != group.hub_device_id {
            return err(
                "workspace_host_mismatch",
                format!(
                    "workspace.hub {hub} does not match group.json hub_device_id {}",
                    group.hub_device_id
                ),
            );
        }
    }

    // ---- devices.json ----
    let devices_bytes = read_raw(data_dir, "control/devices.json")?;
    let rows: Vec<StoredDeviceRow> = serde_json::from_slice(&devices_bytes).map_err(|error| {
        fail(
            "devices_unreadable",
            format!("control/devices.json is not a 2.2.0 device registry: {error}"),
        )
    })?;
    let mut devices: Vec<HostDevice> = Vec::new();
    let mut ignored_device_rows = 0usize;
    for row in rows {
        if let Some(owner) = row.owner.as_deref() {
            if !is_workspace_id(owner) {
                return err(
                    "devices_unreadable",
                    format!("a device row ({}) has a malformed owner workspace", row.id),
                );
            }
            if owner != workspace.id {
                ignored_device_rows += 1;
                continue;
            }
        }
        if !is_id(&row.id) {
            return err(
                "devices_unreadable",
                format!("a device row id is not 64 lowercase hex: {:?}", row.id),
            );
        }
        if let Some(public_key) = row.public_key.as_deref() {
            if !is_id(public_key) || public_key != row.id {
                return err(
                    "devices_unreadable",
                    format!(
                        "device {} has a public_key that does not equal its id",
                        row.id
                    ),
                );
            }
        }
        if let Some(hash) = row.token_hash.as_deref() {
            if !is_id(hash) {
                return err(
                    "devices_unreadable",
                    format!("device {} has a malformed channel token hash", row.id),
                );
            }
        }
        if devices.iter().any(|known| known.id == row.id) {
            return err(
                "duplicate_device",
                format!("device {} appears twice in control/devices.json", row.id),
            );
        }
        devices.push(HostDevice {
            id: row.id,
            name: device_name(row.name.as_deref()),
            public_key: row.public_key,
            has_token_hash: row.token_hash.is_some(),
        });
    }
    devices.sort_by(|left, right| left.id.cmp(&right.id));

    // ---- tokens.json ----
    let tokens_bytes = read_raw(data_dir, "control/tokens.json")?;
    let rows: Vec<Token> = serde_json::from_slice(&tokens_bytes).map_err(|error| {
        fail(
            "tokens_unreadable",
            format!("control/tokens.json is not a 2.2.0 token list: {error}"),
        )
    })?;
    let mut tokens: Vec<Token> = Vec::new();
    let mut ignored_token_rows = 0usize;
    for token in rows {
        match token.owner_hex.as_deref() {
            None => {}
            Some(owner) => {
                if !is_workspace_id(owner) {
                    return err(
                        "tokens_unreadable",
                        format!("token {} carries a malformed owner workspace", token.id),
                    );
                }
                if owner != workspace.id {
                    ignored_token_rows += 1;
                    continue;
                }
            }
        }
        tokens.push(token);
    }

    // ---- audit.db (evidence only) ----
    let audit_path = audit_db
        .map(Path::to_path_buf)
        .unwrap_or_else(|| data_dir.join(AUDIT_DB_FILE));
    let audit = read_audit_digest(&audit_path)?;

    let digests = HostFileDigests {
        group_json_sha256: sha256_hex(&group_bytes),
        workspace_json_sha256: sha256_hex(&workspace_bytes),
        devices_json_sha256: sha256_hex(&devices_bytes),
        tokens_json_sha256: sha256_hex(&tokens_bytes),
    };

    Ok(HostStore {
        data_dir: data_dir.to_path_buf(),
        control_dir,
        group,
        workspace,
        devices,
        tokens,
        digests,
        audit,
        ignored_device_rows,
        ignored_token_rows,
    })
}

/// Hash the old audit index when it exists; absent is `Ok(None)`.
pub fn read_audit_digest(path: &Path) -> Result<Option<AuditDigest>> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => {
            let bytes = fs::read(path).map_err(|error| {
                fail(
                    "audit_unreadable",
                    format!("cannot read the audit index {}: {error}", path.display()),
                )
            })?;
            Ok(Some(AuditDigest {
                bytes: bytes.len() as u64,
                sha256: sha256_hex(&bytes),
            }))
        }
        Ok(_) => err(
            "audit_unreadable",
            format!("{} is not a regular file", path.display()),
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => err(
            "audit_unreadable",
            format!("cannot inspect the audit index {}: {error}", path.display()),
        ),
    }
}

/// Read the 2.2.0 identity file (`<data>/identity.key`) or an explicit key path.
///
/// Returns the signing key and its 64-hex device id. The caller verifies that the id is the old
/// host's `hub_device_id` before signing a bundle.
pub fn read_identity_key(path: &Path) -> Result<(ed25519_dalek::SigningKey, String)> {
    let key = util::read_seed_key(path)?;
    let id = util::key_id(&key);
    Ok((key, id))
}

/// The device id stored in a data directory's `identity.key`, if one exists and is readable.
pub fn identity_id(data_dir: &Path) -> Result<Option<String>> {
    let path = data_dir.join(IDENTITY_FILE);
    match fs::metadata(&path) {
        Ok(_) => {
            let (_, id) = read_identity_key(&path)?;
            Ok(Some(id))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => err(
            "identity_unreadable",
            format!("cannot inspect {}: {error}", path.display()),
        ),
    }
}

/// The exact scope list of a 2.2.0 token row (one device for `device`, a list for `fleet`).
pub fn token_scope(token: &Token) -> Vec<String> {
    match token.kind() {
        TokenKind::Fleet => token.device_ids.clone().unwrap_or_default(),
        TokenKind::Device => vec![token.device_id.clone()],
    }
}

/// The wire spelling of a token kind.
pub fn kind_name(kind: TokenKind) -> &'static str {
    match kind {
        TokenKind::Device => "device",
        TokenKind::Fleet => "fleet",
    }
}

/// Encode bytes as hex for callers that do not import `util` directly.
pub fn hex(bytes: &[u8]) -> String {
    encode_hex(bytes)
}

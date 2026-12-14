//! P3 migration: one snapshot before the first P3 write, one rollback that restores a legacy load.
//!
//! This module owns two things and nothing else: the canonical set of P3-managed files, and the
//! manifest that records their pre-P3 bytes. Adding a P3-managed file without adding it to
//! [`P3_MANAGED_FILES`] is gap G6: a rollback would restore the old files and leave the new one
//! behind, which is not a clean legacy load. P3-5 introduced `join-codes.json`; the original brief
//! named only the five older files, so that one file is the regression this slice closes.
//!
//! A managed file that did not exist at snapshot time is recorded too: the new code may create it
//! afterwards (`join-codes.json` on the first join code), and a rollback that restores the recorded
//! rows while leaving that file behind is the same unclean legacy load from the other side. It is
//! moved into `pre-p3/post-snapshot/`, never deleted, and the rollback refuses if that evidence
//! path is already taken.
//!
//! B6 ruling (Lead): a *new* stored row is written with `v: 1`; a row without `v` keeps reading as
//! the legacy shape; nothing is bulk-migrated. The migration manifest is the first P3 stored shape
//! to carry the marker because it is new and has no back-compat cost. The pre-existing stored
//! shapes (`workspace.json`, `tokens.json`, `sessions.json`) keep their member-absence legacy reads
//! here; adding a write-side `v` to them, with dual-read tests, is the next slice.
//!
//! Since G5 landed, a legacy token's flat tool allow-list also has a service ACL to map to: one
//! ACL row is (one device, one service) and the token's list is per tool. The manifest records
//! that mapping one row per tool, but only where it is exact and reversible - the token names one
//! machine and already lists the whole capability. A partial list would map to an ACL that admits
//! tools the token never allowed, so it keeps the honest legacy claim instead: the record never
//! widens a token's reach.

use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::hash;

/// The migration manifest, always written beside the data it describes.
pub(crate) const MIGRATION_FILE: &str = "p3-migration.json";
/// Where the byte-identical copies live. Kept after a successful rollback until the operator
/// removes them: a rollback never deletes its own evidence.
pub(crate) const BACKUP_DIR: &str = "pre-p3";
/// Where a rollback moves a managed file the new code created after the snapshot.
pub(crate) const RESIDUE_DIR: &str = "post-snapshot";

/// B6, recorded in code as well as in the manifest: new rows carry `v: 1`, absent `v` is legacy,
/// and no existing row is rewritten just to add the marker.
pub(crate) const B6_NOTE: &str = "B6: new stored rows carry v=1; a row without v reads as legacy; no bulk migration. Unknown v is refused whole by rollback.";

/// The ACL half of the mapping note: what a token's tool rows mean, and when they are refused.
pub(crate) const ACL_NOTE: &str = "ACL: a token tool maps to its service only when the token names one machine and lists the whole capability; otherwise the token row keeps legacy_tool_allow_list.";

/// Every file a P3 write can change, named once so `snapshot` and `rollback` walk the same set.
///
/// The five legacy names come from the migration brief. `join-codes.json` is P3-5's own store: the
/// brief's list predates it, and leaving it out is gap G6 (a rollback restores the other five and
/// leaves spent/unspent join codes behind, which is not a clean legacy load). A P3-managed file
/// missing here is not snapshotted and therefore survives a rollback; the tests below assert the
/// full set so adding a seventh managed file breaks them immediately.
pub(crate) const P3_MANAGED_FILES: &[&str] = &[
    "workspace.json",
    "tokens.json",
    "sessions.json",
    "devices.json",
    "codes.json",
    "join-codes.json",
];

/// The claim each legacy file contributes when it is read by P3 code. No secret, no workspace id,
/// no device identity: the mapping file is a local recovery aid, never a wire answer.
fn claim_for(name: &str) -> &'static str {
    match name {
        "workspace.json" => "owner_admin",
        "tokens.json" => "legacy_tool_allow_list",
        "sessions.json" => "owner_principal",
        "devices.json" => "owner_device",
        "codes.json" => "legacy_enrollment_code",
        "join-codes.json" => "member_or_operator_join",
        _ => "legacy",
    }
}

/// One backup row: a file name relative to `<data>`, its exact bytes' digest and its mode.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Backup {
    pub path: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<u32>,
}

/// One legacy fact mapped to the claim P3 reads it as. The row carries no code hash, no plaintext
/// and no workspace id (G6/B5 delta).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mapping {
    pub fact: String,
    pub source: String,
    pub claim: String,
}

/// The on-disk migration record. `v` is the B6 marker: `None` is a legacy marker-less row,
/// `Some(1)` is the defined shape, any other value is refused whole.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationManifest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub v: Option<u8>,
    pub from: u8,
    pub at_ms: u64,
    #[serde(default)]
    pub backups: Vec<Backup>,
    /// Managed files that did not exist when the snapshot was taken. A rollback moves them into
    /// the evidence directory if the new code has created them since.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub absent: Vec<String>,
    #[serde(default)]
    pub mappings: Vec<Mapping>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

/// Why a snapshot or rollback was refused. Every variant is closed set; no workspace id, code hash
/// or token reaches an operator-facing message.
#[derive(Debug)]
pub enum MigrationError {
    /// A manifest already exists: the first write snapshots once, not every write.
    AlreadySnapshotted,
    /// No manifest, or one that cannot be read as a manifest row.
    NoManifest,
    /// `v` is present but is not the one defined shape (B6: refused whole).
    UnsupportedVersion(u8),
    /// A named backup is missing.
    MissingBackup(String),
    /// A named backup no longer hashes to the recorded digest.
    TamperedBackup(String),
    /// A post-snapshot file would overwrite earlier residue evidence.
    ResidueExists(String),
    Io(io::Error),
}

impl fmt::Display for MigrationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadySnapshotted => write!(f, "a P3 migration snapshot already exists"),
            Self::NoManifest => write!(f, "no readable P3 migration manifest"),
            Self::UnsupportedVersion(v) => write!(f, "unsupported P3 migration version: {v}"),
            Self::MissingBackup(name) => write!(f, "missing P3 backup: {name}"),
            Self::TamperedBackup(name) => write!(f, "tampered P3 backup: {name}"),
            Self::ResidueExists(name) => write!(f, "post-snapshot evidence already exists: {name}"),
            Self::Io(error) => write!(f, "P3 migration I/O: {error}"),
        }
    }
}

impl std::error::Error for MigrationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for MigrationError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(unix)]
fn file_mode(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .ok()
        .map(|meta| meta.permissions().mode() & 0o7777)
}

#[cfg(not(unix))]
fn file_mode(_path: &Path) -> Option<u32> {
    None
}

#[cfg(unix)]
fn set_file_mode(path: &Path, mode: Option<u32>) -> io::Result<()> {
    if let Some(mode) = mode {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn set_file_mode(_path: &Path, _mode: Option<u32>) -> io::Result<()> {
    Ok(())
}

/// One mapping row per stored legacy fact: one per element of a JSON array, one for a JSON object.
/// The row names the source file and the claim, never the value (so no code hash or workspace id
/// is copied into the recovery aid). A token's tools get one further row each when they map
/// exactly to a service ACL row.
fn mappings_for(data: &Path) -> Vec<Mapping> {
    let mut rows = Vec::new();
    for name in P3_MANAGED_FILES {
        let bytes = match fs::read(data.join(name)) {
            Ok(bytes) => bytes,
            Err(_) => continue,
        };
        let value: Value = match serde_json::from_slice(&bytes) {
            Ok(value) => value,
            Err(_) => continue,
        };
        // The id space is kept: a legacy workspace id is the new model's workspace id. The row
        // records that identity mapping without copying the id itself.
        if *name == "workspace.json" && value.get("id").is_some() {
            rows.push(Mapping {
                fact: "workspace.json#id".to_owned(),
                source: (*name).to_owned(),
                claim: "workspace_id_kept".to_owned(),
            });
        }
        match value {
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    rows.push(Mapping {
                        fact: format!("{name}[{index}]"),
                        source: (*name).to_owned(),
                        claim: claim_for(name).to_owned(),
                    });
                    if *name == "tokens.json" {
                        push_token_acl_rows(&mut rows, index, item);
                    }
                }
            }
            Value::Object(_) => rows.push(Mapping {
                fact: (*name).to_owned(),
                source: (*name).to_owned(),
                claim: claim_for(name).to_owned(),
            }),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
        }
    }
    rows
}

/// The single machine a token names, or `None` when it names none or several.
///
/// The read mirrors the peer door's: `device_ids` wins when present, else the one `device_id`.
/// An ACL row is (one device, one service), and a mapping row carries no device identity that
/// could disambiguate a fleet token, so a token spanning several machines has no exact mapping.
fn token_device(token: &Value) -> Option<&str> {
    let ids: Vec<&str> = match token.get("device_ids") {
        Some(Value::Array(ids)) => ids.iter().filter_map(Value::as_str).collect(),
        // A stored `null` is absent to the token store's own reader, so it falls through to the
        // single id here too; any other non-list shape is one this reader does not know: refused.
        Some(Value::Null) | None => token
            .get("device_id")
            .and_then(Value::as_str)
            .into_iter()
            .collect(),
        Some(_) => return None,
    };
    let unique: BTreeSet<&str> = ids.into_iter().filter(|id| !id.is_empty()).collect();
    if unique.len() == 1 {
        unique.into_iter().next()
    } else {
        None
    }
}

/// The service ACL one legacy tool entry maps to, or `None` when the mapping is not exact.
///
/// The ACL admits every tool of its service; the token allows a tool at a time. The mapping is
/// recorded only when the token already lists the whole capability, so the ACL admits nothing the
/// token did not allow. A tool the registry does not declare has no known capability: refused,
/// because guessing one could only widen the token.
fn acl_service_for(tool: &str, tools: &[&str]) -> Option<&'static str> {
    let capability = summrise_core::registry::CAPABILITIES
        .iter()
        .find(|capability| {
            capability
                .tools
                .iter()
                .any(|declared| declared.name == tool)
        })?;
    if capability
        .tools
        .iter()
        .all(|declared| tools.contains(&declared.name))
    {
        Some(capability.name)
    } else {
        None
    }
}

/// One row per token tool that maps exactly to a G5 service ACL row: the legacy tool entry in
/// `fact`, the service in `claim`.
///
/// The pair is its own inverse: a claim's facts are exactly the capability's tools for that
/// token, so reading the claim back yields the narrower allow-list, never a broader one.
fn push_token_acl_rows(rows: &mut Vec<Mapping>, index: usize, token: &Value) {
    if token_device(token).is_none() {
        return;
    }
    let Some(tools) = token.get("tools").and_then(Value::as_array) else {
        return;
    };
    let names: Vec<&str> = tools.iter().filter_map(Value::as_str).collect();
    for (tool_index, tool) in tools.iter().enumerate() {
        let Some(tool) = tool.as_str() else {
            continue;
        };
        if let Some(service) = acl_service_for(tool, &names) {
            rows.push(Mapping {
                fact: format!("tokens.json[{index}].tools[{tool_index}]"),
                source: "tokens.json".to_owned(),
                claim: format!("service_acl:{service}"),
            });
        }
    }
}

/// Copy every existing P3-managed file to `<data>/pre-p3/` and write the v1 manifest once.
/// Files that do not exist yet have no backup row; a later first write can still be rolled back
/// because rollback only restores rows it recorded.
pub fn snapshot(data: &Path) -> Result<MigrationManifest, MigrationError> {
    let manifest_path = data.join(MIGRATION_FILE);
    if manifest_path.exists() {
        return Err(MigrationError::AlreadySnapshotted);
    }

    let backup_dir: PathBuf = data.join(BACKUP_DIR);
    fs::create_dir_all(&backup_dir)?;

    let mut backups = Vec::new();
    let mut absent = Vec::new();
    for name in P3_MANAGED_FILES {
        let source = data.join(name);
        if !source.exists() {
            absent.push((*name).to_owned());
            continue;
        }
        let bytes = fs::read(&source)?;
        let mode = file_mode(&source);
        let destination = backup_dir.join(name);
        fs::write(&destination, &bytes)?;
        set_file_mode(&destination, mode)?;
        backups.push(Backup {
            path: (*name).to_owned(),
            sha256: hash::sha256_hex(&bytes),
            mode,
        });
    }

    let manifest = MigrationManifest {
        v: Some(1),
        from: 0,
        at_ms: now_ms(),
        backups,
        absent,
        mappings: mappings_for(data),
        notes: Some(format!("{B6_NOTE} {ACL_NOTE}")),
    };
    crate::store::write_json_atomic_without_backup(&manifest_path, &manifest)?;
    Ok(manifest)
}

/// Verify every recorded digest before touching a single file, then restore byte-identically and
/// remove the manifest only after the restore succeeds. Backups are kept for the operator.
pub fn rollback(data: &Path) -> Result<(), MigrationError> {
    let manifest_path = data.join(MIGRATION_FILE);
    let bytes = fs::read(&manifest_path).map_err(|_| MigrationError::NoManifest)?;
    let manifest: MigrationManifest =
        serde_json::from_slice(&bytes).map_err(|_| MigrationError::NoManifest)?;

    // B6 dual-read: absent `v` is the legacy marker-less row and is read with defaults; `v: 1` is
    // the defined shape; any other value is refused whole before any file is touched.
    match manifest.v {
        None | Some(1) => {}
        Some(other) => return Err(MigrationError::UnsupportedVersion(other)),
    }

    // Verify the whole set first: a tampered backup must not leave a half-restored data dir.
    let mut verified = Vec::new();
    for backup in &manifest.backups {
        let backup_path = data.join(BACKUP_DIR).join(&backup.path);
        let bytes = fs::read(&backup_path)
            .map_err(|_| MigrationError::MissingBackup(backup.path.clone()))?;
        if hash::sha256_hex(&bytes) != backup.sha256 {
            return Err(MigrationError::TamperedBackup(backup.path.clone()));
        }
        verified.push((backup.path.clone(), bytes, backup.mode));
    }

    // A file the new code created after the snapshot has no backup. Leaving it behind is not a
    // clean legacy load, so it is moved into the evidence directory - and the whole rollback is
    // refused if that would overwrite an earlier move, before any file is touched.
    let mut residue = Vec::new();
    for name in &manifest.absent {
        let path = data.join(name);
        if !path.exists() {
            continue;
        }
        let destination = data.join(BACKUP_DIR).join(RESIDUE_DIR).join(name);
        if destination.exists() {
            return Err(MigrationError::ResidueExists(name.clone()));
        }
        residue.push((path, destination));
    }

    for (name, bytes, mode) in verified {
        let destination = data.join(&name);
        fs::write(&destination, &bytes)?;
        set_file_mode(&destination, mode)?;
    }

    if !residue.is_empty() {
        fs::create_dir_all(data.join(BACKUP_DIR).join(RESIDUE_DIR))?;
        for (path, destination) in residue {
            fs::rename(path, destination)?;
        }
    }

    fs::remove_file(&manifest_path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, Console, OpsPolicy};
    use ed25519_dalek::SigningKey;
    use serde_json::json;
    use std::net::Ipv4Addr;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(label: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let unique = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "summrise-p3-migration-{}-{unique}-{label}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("a test data dir is creatable");
            Self(path)
        }

        fn join(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// The six names P3-5 can write. Keeping the expected set here means adding a seventh P3 file
    /// to the product without adding it to the snapshot set breaks this test immediately (G6).
    const EXPECTED_MANAGED_FILES: &[&str] = &[
        "workspace.json",
        "tokens.json",
        "sessions.json",
        "devices.json",
        "codes.json",
        "join-codes.json",
    ];

    fn write_legacy_fixture(dir: &TestDir) {
        for (index, name) in EXPECTED_MANAGED_FILES.iter().enumerate() {
            let bytes = format!(
                "{{\"legacy\":{index},\"padding\":\"{}\"}}",
                name.replace('.', "-")
            );
            fs::write(dir.join(name), bytes).expect("a legacy fixture file is writable");
        }
    }

    #[test]
    fn every_p3_managed_file_is_in_the_snapshot_set() {
        for name in EXPECTED_MANAGED_FILES {
            assert!(
                P3_MANAGED_FILES.contains(name),
                "{name} is P3-managed (P3-5 added it) and must be in the snapshot set, or rollback leaves it behind (G6)"
            );
        }
    }

    #[test]
    fn snapshot_backs_up_every_p3_managed_file_including_join_codes() {
        let dir = TestDir::new("snapshot-all");
        write_legacy_fixture(&dir);

        let manifest = snapshot(&dir.0).expect("the first snapshot succeeds");
        for name in EXPECTED_MANAGED_FILES {
            let backup = dir.join(BACKUP_DIR).join(name);
            assert!(backup.exists(), "no backup was taken for {name}");
        }
        assert_eq!(manifest.backups.len(), EXPECTED_MANAGED_FILES.len());
        assert!(manifest
            .mappings
            .iter()
            .any(|row| row.source == "join-codes.json"));
    }

    #[test]
    fn rollback_restores_every_p3_managed_file_byte_identically() {
        let dir = TestDir::new("rollback-all");
        write_legacy_fixture(&dir);
        let before: Vec<(String, Vec<u8>)> = EXPECTED_MANAGED_FILES
            .iter()
            .map(|name| ((*name).to_owned(), fs::read(dir.join(name)).unwrap()))
            .collect();

        snapshot(&dir.0).expect("snapshot succeeds");
        for (name, _) in &before {
            fs::write(dir.join(name), b"{\"p3\":\"a later write\"}").unwrap();
        }

        rollback(&dir.0).expect("rollback succeeds");
        for (name, bytes) in &before {
            assert_eq!(
                fs::read(dir.join(name)).unwrap(),
                *bytes,
                "{name} was not restored"
            );
        }
        assert!(
            !dir.join(MIGRATION_FILE).exists(),
            "the manifest is removed after restore"
        );
        for name in EXPECTED_MANAGED_FILES {
            assert!(
                dir.join(BACKUP_DIR).join(name).exists(),
                "backups are kept for the operator"
            );
        }
    }

    #[test]
    fn the_migration_manifest_is_written_with_the_v1_marker() {
        let dir = TestDir::new("v1-marker");
        let manifest = snapshot(&dir.0).expect("snapshot succeeds");
        assert_eq!(manifest.v, Some(1));
        let raw: Value =
            serde_json::from_slice(&fs::read(dir.join(MIGRATION_FILE)).unwrap()).unwrap();
        assert_eq!(raw["v"], 1, "a new stored row is written with v: 1 (B6)");
        assert!(raw["notes"].as_str().unwrap().contains("B6"));
    }

    #[test]
    fn a_manifest_without_v_reads_as_a_legacy_row() {
        let dir = TestDir::new("legacy-v");
        fs::write(
            dir.join(MIGRATION_FILE),
            r#"{"from":0,"at_ms":1,"backups":[],"mappings":[]}"#,
        )
        .unwrap();
        let manifest: MigrationManifest =
            serde_json::from_slice(&fs::read(dir.join(MIGRATION_FILE)).unwrap()).unwrap();
        assert_eq!(manifest.v, None, "absent v keeps reading as legacy (B6)");
    }

    #[test]
    fn an_unknown_migration_version_is_refused_whole() {
        let dir = TestDir::new("unknown-v");
        write_legacy_fixture(&dir);
        snapshot(&dir.0).expect("snapshot succeeds");
        let path = dir.join(MIGRATION_FILE);
        let mut raw: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        raw["v"] = Value::from(2);
        fs::write(&path, serde_json::to_vec(&raw).unwrap()).unwrap();

        assert!(matches!(
            rollback(&dir.0),
            Err(MigrationError::UnsupportedVersion(2))
        ));
        assert!(
            path.exists(),
            "a refused rollback does not remove the manifest"
        );
    }

    #[test]
    fn a_tampered_backup_refuses_the_rollback() {
        let dir = TestDir::new("tampered");
        write_legacy_fixture(&dir);
        snapshot(&dir.0).expect("snapshot succeeds");
        fs::write(dir.join(BACKUP_DIR).join("tokens.json"), b"tampered").unwrap();

        assert!(matches!(
            rollback(&dir.0),
            Err(MigrationError::TamperedBackup(name)) if name == "tokens.json"
        ));
        assert!(
            String::from_utf8(fs::read(dir.join("tokens.json")).unwrap())
                .unwrap()
                .contains("legacy"),
            "no file is restored when any digest fails"
        );
    }

    #[test]
    fn the_first_write_snapshots_once() {
        let dir = TestDir::new("once");
        write_legacy_fixture(&dir);
        snapshot(&dir.0).expect("first snapshot succeeds");
        assert!(matches!(
            snapshot(&dir.0),
            Err(MigrationError::AlreadySnapshotted)
        ));
    }

    /// A store the new code created after the snapshot has no backup, so a rollback that only
    /// restores recorded rows leaves it behind: the legacy load would not be clean. It is moved
    /// into the evidence directory instead of deleted.
    #[test]
    fn rollback_moves_a_post_snapshot_file_aside_instead_of_leaving_it() {
        let dir = TestDir::new("residue");
        write_legacy_fixture(&dir);
        fs::remove_file(dir.join("join-codes.json")).expect("the legacy dir predates the store");
        snapshot(&dir.0).expect("snapshot succeeds");
        fs::write(dir.join("join-codes.json"), b"[{\"code\":\"later\"}]").unwrap();

        rollback(&dir.0).expect("rollback succeeds");
        assert!(
            !dir.join("join-codes.json").exists(),
            "a post-snapshot store is not left in the legacy load"
        );
        assert_eq!(
            fs::read(
                dir.join(BACKUP_DIR)
                    .join("post-snapshot")
                    .join("join-codes.json")
            )
            .unwrap(),
            b"[{\"code\":\"later\"}]",
            "the bytes are kept as evidence, not deleted"
        );
    }

    /// The move is verified before any file is touched: an existing evidence file is never
    /// overwritten, and the legacy files are not half-restored.
    #[test]
    fn a_rollback_refuses_when_its_residue_evidence_would_be_overwritten() {
        let dir = TestDir::new("residue-exists");
        write_legacy_fixture(&dir);
        fs::remove_file(dir.join("join-codes.json")).expect("the legacy dir predates the store");
        snapshot(&dir.0).expect("snapshot succeeds");
        fs::write(dir.join("join-codes.json"), b"[]").unwrap();
        let evidence = dir.join(BACKUP_DIR).join("post-snapshot");
        fs::create_dir_all(&evidence).unwrap();
        fs::write(evidence.join("join-codes.json"), b"earlier evidence").unwrap();

        assert!(matches!(
            rollback(&dir.0),
            Err(MigrationError::ResidueExists(name)) if name == "join-codes.json"
        ));
        assert!(
            dir.join("join-codes.json").exists(),
            "the refused rollback leaves the data dir as it was"
        );
        assert_eq!(
            fs::read(evidence.join("join-codes.json")).unwrap(),
            b"earlier evidence",
            "the earlier evidence is untouched"
        );
    }

    /// The ACL half of a token row is emitted only when it cannot widen the token: the token
    /// already lists every tool of the service. A partial list and a tool no capability declares
    /// keep the legacy claim instead.
    #[test]
    fn a_token_tool_maps_to_its_service_acl_only_when_that_cannot_widen_it() {
        let files = summrise_core::registry::CAPABILITIES
            .iter()
            .find(|capability| capability.name == "files")
            .expect("the files capability is declared");
        let whole: Vec<&str> = files.tools.iter().map(|tool| tool.name).collect();
        assert!(
            whole.len() > 1,
            "the widening case needs a capability with more than one tool"
        );

        assert_eq!(
            acl_service_for(whole[0], &whole),
            Some("files"),
            "the whole capability is exactly one ACL row"
        );
        assert_eq!(
            acl_service_for(whole[0], &whole[1..]),
            None,
            "a partial list would map to an ACL admitting the tools it never allowed"
        );
        assert_eq!(
            acl_service_for("no-such-capability.tool", &["no-such-capability.tool"]),
            None,
            "a tool the registry does not declare has no known capability"
        );
    }

    /// One ACL row names one device, so only a token that names exactly one machine has an exact
    /// target. A fleet token, an empty id and a list the store would not read are all refused.
    #[test]
    fn only_a_token_that_names_one_machine_has_a_single_acl_target() {
        let a = "a1".repeat(32);
        let b = "b2".repeat(32);
        let one = serde_json::json!({ "device_id": a, "tools": [] });
        assert_eq!(token_device(&one), Some(a.as_str()));
        let fleet = serde_json::json!({ "device_id": "", "device_ids": [a, b] });
        assert_eq!(token_device(&fleet), None, "one ACL row names one device");
        let single = serde_json::json!({ "device_ids": [a] });
        assert_eq!(token_device(&single), Some(a.as_str()));
        let null = serde_json::json!({ "device_id": a, "device_ids": null });
        assert_eq!(
            token_device(&null),
            Some(a.as_str()),
            "a stored null list is absent to the token store, so it reads as the single id"
        );
        let empty = serde_json::json!({ "device_id": "" });
        assert_eq!(token_device(&empty), None);
        let odd = serde_json::json!({ "device_ids": 5 });
        assert_eq!(token_device(&odd), None, "a shape the store cannot read");
    }
    const OPERATOR_TOKEN: [u8; 32] = [0x31; 32];
    const GRANT_SEED: [u8; 32] = [0x32; 32];
    const DEVICE_A_KEY: u8 = 0xa1;
    const DEVICE_B_KEY: u8 = 0xb2;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn write_private(path: &Path, body: String) {
        fs::write(path, body).expect("the fixture is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))
                .expect("the fixture is private");
        }
    }

    fn signing_key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    fn public_hex(key: &SigningKey) -> String {
        hex(key.verifying_key().as_bytes())
    }

    /// G6: the migration record maps every legacy fact to its tenancy claim, and a rollback is a real
    /// backout - byte-identical legacy files, no post-snapshot residue, and a re-read that invents no
    /// ACL rows. The service-ACL half of the mapping is G5's shape and is not on this branch yet; the
    /// token row keeps the honest legacy allow-list claim.
    #[tokio::test]
    async fn a_legacy_fixture_maps_every_fact_and_rolls_back_to_a_clean_legacy_load() {
        let dir = TestDir::new("g6-migration");
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data directory is creatable");
        let operator = dir.join("operator.token");
        write_private(&operator, hex(&OPERATOR_TOKEN));
        let grant_key = dir.join("grant.key");
        write_private(&grant_key, hex(&GRANT_SEED));

        let key = signing_key(DEVICE_A_KEY);
        let device_id = public_hex(&key);
        let workspace_id = "5a".repeat(16);
        let legacy: Vec<(&str, Value)> = vec![
            (
                "workspace.json",
                json!({ "id": workspace_id, "name": "legacy" }),
            ),
            (
                "devices.json",
                json!([{
                    "id": device_id,
                    "public_key": device_id,
                    "registered_at_ms": 1,
                    "last_seen_ms": 1,
                }]),
            ),
            (
                "sessions.json",
                json!([{
                    "token_hash": "11".repeat(32),
                    "csrf": "22".repeat(32),
                    "expires_at_ms": u64::MAX,
                }]),
            ),
            (
                "tokens.json",
                json!([{
                    "id": "aa".repeat(32),
                    "name": "legacy-machine",
                    "device_id": device_id,
                    "tools": ["files.read"],
                    "allow_destructive": false,
                    "created_at_ms": 1_000,
                    "hash": "33".repeat(32),
                }]),
            ),
        ];
        let before: Vec<(&str, Vec<u8>)> = legacy
            .iter()
            .map(|(name, value)| {
                let bytes = serde_json::to_vec(value).expect("the fixture serializes");
                write_private(
                    &data.join(name),
                    String::from_utf8(bytes.clone()).expect("JSON is UTF-8"),
                );
                (*name, bytes)
            })
            .collect();

        // The migration pass records one row per legacy fact: the workspace object and its kept id
        // space, and one row for each row of the three registries. No value is copied into a row.
        let manifest = snapshot(&data).expect("the first migration pass snapshots");
        let rows = |source: &str| {
            manifest
                .mappings
                .iter()
                .filter(|row| row.source == source)
                .count()
        };
        assert_eq!(
            rows("workspace.json"),
            2,
            "the workspace object and its kept id space: {:?}",
            manifest.mappings
        );
        assert_eq!(rows("devices.json"), 1);
        assert_eq!(rows("sessions.json"), 1);
        assert_eq!(rows("tokens.json"), 1);
        assert_eq!(
            manifest.mappings.len(),
            5,
            "one row per legacy fact and no invented row: {:?}",
            manifest.mappings
        );
        for row in &manifest.mappings {
            assert!(
                !format!("{row:?}").contains(&workspace_id),
                "the recovery aid never carries a workspace id: {row:?}"
            );
        }

        let config = Config {
            operator_token_file: operator,
            grant_key_file: grant_key,
            subkey: None,
            data: data.clone(),
            bind: Ipv4Addr::LOCALHOST.into(),
            port: 0,
            version: env!("CARGO_PKG_VERSION").to_owned(),
            entry_listener: false,
            access: None,
            trusted_proxy: None,
            ops_policy: OpsPolicy::default(),
            mesh_broker: None,
            mesh_broker_trust: summrise_mesh::BrokerTrust::default(),
            ops_frame_upstream: None,
            ops_device_token_file: None,
            ops_frame_device: None,
        };
        let console = Console::load(&config).expect("the legacy fixture starts the console");
        // Loading adopts the ownerless rows and rewrites those files in place; what they were is still
        // recorded, one row per fact, so the backout below is the migration a later read can trust.
        let recorded: Value = serde_json::from_slice(
            &fs::read(data.join("p3-migration.json")).expect("the manifest survives the load"),
        )
        .expect("the manifest is JSON");
        assert_eq!(
            recorded["mappings"]
                .as_array()
                .expect("the mappings are an array")
                .len(),
            5,
            "the load adds no mapping row: {recorded}"
        );
        drop(console);

        // A store created after the snapshot: a clean legacy load must not leave it behind.
        fs::write(data.join("join-codes.json"), b"[]").expect("a post-snapshot store is written");

        rollback(&data).expect("the rollback restores the legacy load");
        for (name, bytes) in &before {
            assert_eq!(
                &fs::read(data.join(name)).expect("the restored file is readable"),
                bytes,
                "{name} was not restored byte-identically"
            );
        }
        assert!(
            !data.join("join-codes.json").exists(),
            "a post-snapshot file is not left in the legacy load"
        );
        assert!(
            data.join("pre-p3/post-snapshot/join-codes.json").exists(),
            "it is kept as evidence, not deleted"
        );
        assert!(
            !data.join("p3-migration.json").exists(),
            "the manifest is removed only after the restore"
        );

        // Re-reading the restored files works, and the second read mints no ACL row: the token keeps
        // its legacy allow list and the workspace gains no service grant or share.
        let reread = Console::load(&config).expect("the restored legacy files load again");
        drop(reread);
        for name in [
            "workspace.json",
            "tokens.json",
            "sessions.json",
            "devices.json",
        ] {
            let text = fs::read_to_string(data.join(name)).expect("the re-read file is readable");
            assert!(
                !text.contains("service_grants") && !text.contains("\"shares\""),
                "{name} gained an ACL row on re-read: {text}"
            );
        }
        let second = snapshot(&data).expect("a second migration pass snapshots");
        assert_eq!(
            second.mappings.len(),
            5,
            "the re-read adds no mapping row: {:?}",
            second.mappings
        );
    }

    /// G6b: G5's service ACL is on main, so a legacy token's flat tool allow-list maps to it - one
    /// manifest row per tool, and only where the mapping is exact and reversible. A partial tool list
    /// (the ACL would admit tools the token never allowed) and a fleet token (one ACL row names one
    /// device) keep the honest legacy claim instead: the record never widens a token's reach.
    #[tokio::test]
    async fn a_legacy_token_tool_list_maps_to_its_service_acl_and_reverses() {
        let dir = TestDir::new("g6b-acl");
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data directory is creatable");
        let operator = dir.join("operator.token");
        write_private(&operator, hex(&OPERATOR_TOKEN));
        let grant_key = dir.join("grant.key");
        write_private(&grant_key, hex(&GRANT_SEED));

        let files = summrise_core::registry::CAPABILITIES
            .iter()
            .find(|capability| capability.name == "files")
            .expect("the files capability is declared");
        let files_tools: Vec<&str> = files.tools.iter().map(|tool| tool.name).collect();
        assert!(
            files_tools.len() > 1,
            "the widening case needs a capability with more than one tool"
        );

        let key = signing_key(DEVICE_A_KEY);
        let device_id = public_hex(&key);
        let fleet_key = signing_key(DEVICE_B_KEY);
        let fleet_device_id = public_hex(&fleet_key);
        let workspace_id = "5a".repeat(16);

        // Three legacy tokens: one that already lists the whole `files` capability, one that lists a
        // single tool of it, and one fleet token that lists the whole capability on two machines.
        let full_token = json!({
            "id": "aa".repeat(32),
            "name": "legacy-full",
            "device_id": device_id.clone(),
            "tools": files_tools.clone(),
            "allow_destructive": false,
            "created_at_ms": 1_000,
            "hash": "33".repeat(32),
        });
        let partial_token = json!({
            "id": "bb".repeat(32),
            "name": "legacy-partial",
            "device_id": device_id.clone(),
            "tools": [files_tools[0]],
            "allow_destructive": false,
            "created_at_ms": 1_001,
            "hash": "44".repeat(32),
        });
        let fleet_token = json!({
            "id": "cc".repeat(32),
            "name": "legacy-fleet",
            "device_id": "",
            "device_ids": [device_id.clone(), fleet_device_id.clone()],
            "tools": files_tools.clone(),
            "allow_destructive": false,
            "created_at_ms": 1_002,
            "hash": "55".repeat(32),
        });
        let legacy: Vec<(&str, Value)> = vec![
            (
                "workspace.json",
                json!({ "id": workspace_id, "name": "legacy" }),
            ),
            (
                "devices.json",
                json!([
                    {
                        "id": device_id,
                        "public_key": device_id,
                        "registered_at_ms": 1,
                        "last_seen_ms": 1,
                    },
                    {
                        "id": fleet_device_id,
                        "public_key": fleet_device_id,
                        "registered_at_ms": 2,
                        "last_seen_ms": 2,
                    },
                ]),
            ),
            (
                "sessions.json",
                json!([{
                    "token_hash": "11".repeat(32),
                    "csrf": "22".repeat(32),
                    "expires_at_ms": u64::MAX,
                }]),
            ),
            (
                "tokens.json",
                json!([full_token, partial_token, fleet_token]),
            ),
        ];
        let before: Vec<(&str, Vec<u8>)> = legacy
            .iter()
            .map(|(name, value)| {
                let bytes = serde_json::to_vec(value).expect("the fixture serializes");
                write_private(
                    &data.join(name),
                    String::from_utf8(bytes.clone()).expect("JSON is UTF-8"),
                );
                (*name, bytes)
            })
            .collect();

        let manifest = snapshot(&data).expect("the first migration pass snapshots");
        let acl_rows: Vec<_> = manifest
            .mappings
            .iter()
            .filter(|row| row.claim.starts_with("service_acl:"))
            .collect();
        assert_eq!(
            acl_rows.len(),
            files_tools.len(),
            "one ACL row per tool of the fully listed capability: {:?}",
            manifest.mappings
        );
        for (tool_index, row) in acl_rows.iter().enumerate() {
            assert_eq!(row.source, "tokens.json");
            assert_eq!(row.fact, format!("tokens.json[0].tools[{tool_index}]"));
            assert_eq!(row.claim, "service_acl:files");
        }

        // Reversible: reading the claim's facts back yields exactly the capability's tool set, so an
        // ACL row cannot be un-mapped into a broader allow-list than the token had.
        let mut reversed = std::collections::BTreeSet::new();
        for row in &acl_rows {
            let start = row
                .fact
                .find(".tools[")
                .expect("an ACL row names a tool entry")
                + ".tools[".len();
            let end = start
                + row.fact[start..]
                    .find(']')
                    .expect("the tool index is closed");
            let tool_index: usize = row.fact[start..end]
                .parse()
                .expect("the tool index is a number");
            reversed.insert(files_tools[tool_index]);
        }
        let whole: std::collections::BTreeSet<&str> = files_tools.iter().copied().collect();
        assert_eq!(
            reversed, whole,
            "reversing the ACL row yields exactly the token's tools, never more"
        );

        // Refused safely: no ACL row for the partial list or the fleet token, and both keep the
        // honest legacy claim rather than an invented ACL.
        for index in [1usize, 2] {
            let prefix = format!("tokens.json[{index}].tools[");
            assert!(
                !manifest
                    .mappings
                    .iter()
                    .any(|row| row.fact.starts_with(&prefix)),
                "token {index} must not be mapped to an ACL: {:?}",
                manifest.mappings
            );
            assert!(
                manifest
                    .mappings
                    .iter()
                    .any(|row| row.fact == format!("tokens.json[{index}]")
                        && row.claim == "legacy_tool_allow_list"),
                "token {index} keeps the legacy claim"
            );
        }
        for row in &manifest.mappings {
            assert!(
                !format!("{row:?}").contains(&workspace_id),
                "the recovery aid never carries a workspace id: {row:?}"
            );
        }

        let config = Config {
            operator_token_file: operator,
            grant_key_file: grant_key,
            subkey: None,
            data: data.clone(),
            bind: Ipv4Addr::LOCALHOST.into(),
            port: 0,
            version: env!("CARGO_PKG_VERSION").to_owned(),
            entry_listener: false,
            access: None,
            trusted_proxy: None,
            ops_policy: OpsPolicy::default(),
            mesh_broker: None,
            mesh_broker_trust: summrise_mesh::BrokerTrust::default(),
            ops_frame_upstream: None,
            ops_device_token_file: None,
            ops_frame_device: None,
        };
        let console = Console::load(&config).expect("the legacy fixture starts the console");
        let recorded: Value = serde_json::from_slice(
            &fs::read(data.join("p3-migration.json")).expect("the manifest survives the load"),
        )
        .expect("the manifest is JSON");
        assert_eq!(
            recorded["mappings"]
                .as_array()
                .expect("the mappings are an array")
                .len(),
            manifest.mappings.len(),
            "the load adds no mapping row: {recorded}"
        );
        drop(console);

        rollback(&data).expect("the rollback restores the legacy load");
        for (name, bytes) in &before {
            assert_eq!(
                &fs::read(data.join(name)).expect("the restored file is readable"),
                bytes,
                "{name} was not restored byte-identically"
            );
        }
        assert!(
            !data.join("p3-migration.json").exists(),
            "the manifest is removed only after the restore"
        );
        for name in ["workspace.json", "tokens.json"] {
            let text = fs::read_to_string(data.join(name)).expect("the restored file is readable");
            assert!(
                !text.contains("service_grants") && !text.contains("\"shares\""),
                "{name} kept an ACL row after the rollback: {text}"
            );
        }

        // The restored allow-list reads back exactly as before: the mapping is a fixed point, so the
        // rollback mapping and the forward mapping agree.
        let reread = Console::load(&config).expect("the restored legacy files load again");
        drop(reread);
        let second = snapshot(&data).expect("a second migration pass snapshots");
        assert_eq!(
            second.mappings, manifest.mappings,
            "the re-read records the same rows: the ACL mapping is reversible"
        );
    }
}

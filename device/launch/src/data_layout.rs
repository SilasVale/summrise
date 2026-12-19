//! The Windows data root under the installation directory, and the one-time migration from the
//! legacy `C:\ProgramData\Summrise` root.
//!
//! New installs keep every durable device file under `<install>\data` (`state.json`, identity,
//! install token, group/control stores, workspace, browser profile, record, logs). The legacy
//! root is read only as a migration source: [`migrate_data_dir`] copies it to a protected staging
//! directory beside the target, verifies every byte, writes a [`LayoutMarker`], and renames the
//! staging directory into place. The legacy source is never modified or deleted by this module;
//! the installer removes it only after the migrated service answers health.
//!
//! The installed process is the launcher; the helper and desktop shell only need the narrow
//! per-boot pointer files under `C:\ProgramData\SummriseHelper` (documented in the data-layout
//! design). Those are not product data and are never copied by this module.
//!
//! Everything here is pure `std` filesystem work with an injected [`DataMigrationHost`] for the
//! two OS facts (free space and the protected DACL), so the preflight, copy, verification,
//! idempotence, conflict refusal and rollback are exercised on Linux as well as Windows.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use serde::{Deserialize, Serialize};

use crate::{copy_file_synced, now_ms, sync_dir, write_atomic_bytes};

/// The data directory name under `<install>`.
pub const DATA_DIR_NAME: &str = "data";

/// The marker that says a data directory was created or migrated under the install-data layout.
///
/// Its presence is what makes the migration idempotent and what keeps a non-empty target from
/// being mistaken for an empty one. A target without the marker is never overwritten.
pub const LAYOUT_MARKER: &str = "data-layout.json";

/// The marker schema written by this version.
pub const LAYOUT_SCHEMA: u32 = 1;

/// The marker's layout name.
pub const LAYOUT_NAME: &str = "install-data";

/// The legacy machine-wide data root every installer through 2.2.1 wrote.
pub const LEGACY_DATA_DIR: &str = r"C:\ProgramData\Summrise";

/// The documented narrow public-pointer directory. It holds only this boot's `device.port` and
/// `helper.token` for the logged-in user's helper/desktop; it is not a product data root.
pub const PUBLIC_POINTER_DIR: &str = r"C:\ProgramData\SummriseHelper";

/// The user-readable port file inside [`PUBLIC_POINTER_DIR`].
pub const PUBLIC_PORT_FILE: &str = "device.port";

/// The user-readable helper token file inside [`PUBLIC_POINTER_DIR`].
pub const PUBLIC_TOKEN_FILE: &str = "helper.token";

/// Extra space required beyond the copied bytes (marker, directory entries, filesystem slack).
const FREE_SPACE_MARGIN: u64 = 64 * 1024;

/// `<install>\data` — the one data root for new installs.
pub fn default_data_dir(install: &Path) -> PathBuf {
    install.join(DATA_DIR_NAME)
}

/// `<data>\data-layout.json`.
pub fn layout_marker_path(data: &Path) -> PathBuf {
    data.join(LAYOUT_MARKER)
}

/// The layout marker written into `<data>`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutMarker {
    /// Marker schema; only [`LAYOUT_SCHEMA`] is accepted by this version.
    pub schema: u32,
    /// Layout name ([`LAYOUT_NAME`]).
    pub layout: String,
    /// The legacy directory this tree was copied from, when it was migrated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migrated_from: Option<String>,
    /// When the migration ran, Unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migrated_at_ms: Option<u64>,
    /// Regular files copied, when migrated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<u64>,
    /// Bytes copied, when migrated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
}

/// Read `<data>\data-layout.json`: `None` when absent, the parsed marker when present, and an error
/// for an unreadable or malformed marker (a corrupt marker must not be treated as absent).
pub fn read_layout_marker(data: &Path) -> Result<Option<LayoutMarker>, String> {
    let path = layout_marker_path(data);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "cannot read the data-layout marker {}: {error}",
                path.display()
            ))
        }
    };
    let marker: LayoutMarker = serde_json::from_slice(&bytes).map_err(|error| {
        format!(
            "the data-layout marker {} is not valid JSON: {error}",
            path.display()
        )
    })?;
    if marker.schema != LAYOUT_SCHEMA {
        return Err(format!(
            "the data-layout marker {} has schema {} (this version understands {LAYOUT_SCHEMA})",
            path.display(),
            marker.schema
        ));
    }
    if marker.layout != LAYOUT_NAME {
        return Err(format!(
            "the data-layout marker {} names layout {:?} (expected {LAYOUT_NAME:?})",
            path.display(),
            marker.layout
        ));
    }
    Ok(Some(marker))
}

/// Ensure an install-managed data root carries a layout marker.
///
/// Returns `true` when it wrote the marker, `false` when one was already present (including a
/// migration marker, which is left untouched). A fresh install calls this after protecting the
/// data directory; a migration writes its own marker into the staging tree before the rename.
pub fn ensure_layout_marker(data: &Path) -> Result<bool, String> {
    if read_layout_marker(data)?.is_some() {
        return Ok(false);
    }
    fs::create_dir_all(data).map_err(|error| {
        format!(
            "cannot create the data directory {}: {error}",
            data.display()
        )
    })?;
    let marker = LayoutMarker {
        schema: LAYOUT_SCHEMA,
        layout: LAYOUT_NAME.to_string(),
        migrated_from: None,
        migrated_at_ms: None,
        files: None,
        bytes: None,
    };
    let bytes = serde_json::to_vec_pretty(&marker)
        .map_err(|error| format!("cannot encode the data-layout marker: {error}"))?;
    write_atomic_bytes(&layout_marker_path(data), &bytes).map_err(|error| {
        format!(
            "cannot write the data-layout marker {}: {error}",
            layout_marker_path(data).display()
        )
    })?;
    Ok(true)
}

/// The OS facts a data migration needs beyond ordinary filesystem calls.
pub trait DataMigrationHost {
    /// Free bytes available on the volume that holds `path` (or its nearest existing ancestor).
    fn available_space(&self, path: &Path) -> Result<u64, String>;

    /// Protect `path` so files copied into it inherit the data directory's safe DACL.
    ///
    /// On Windows this is `summrise_winsec::protect_dir`; a failure is a refusal, never a warning.
    fn protect_staging_dir(&self, path: &Path) -> Result<(), String>;
}

/// What [`migrate_data_dir`] found, or did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DataMigrationOutcome {
    /// The legacy source is absent; the target was not touched.
    NothingToMigrate {
        /// The target data root that was left alone.
        target: PathBuf,
    },
    /// The target already carries a layout marker (or is an install-managed tree), so the legacy
    /// source was left untouched. This is the idempotent second run.
    AlreadyMigrated {
        /// The legacy source found on disk.
        source: PathBuf,
        /// The existing data root.
        target: PathBuf,
    },
    /// The legacy source was copied, verified and atomically installed at the target.
    Migrated {
        /// The legacy source, left in place as the rollback copy.
        source: PathBuf,
        /// The new data root.
        target: PathBuf,
        /// Regular files copied.
        files: u64,
        /// Bytes copied.
        bytes: u64,
    },
}

/// A completed data migration transaction.
///
/// Dropping the value keeps the migrated tree. Call [`DataMigration::rollback`] when a later
/// step (service registration, startup or health) fails before the new layout is proven; the
/// legacy source is untouched throughout, so rollback only removes the new target.
pub struct DataMigration {
    outcome: DataMigrationOutcome,
    target_existed_empty: bool,
}

impl DataMigration {
    /// What the migration found or did.
    pub fn outcome(&self) -> &DataMigrationOutcome {
        &self.outcome
    }

    /// Whether this call actually copied and installed a new data root.
    pub fn migrated(&self) -> bool {
        matches!(self.outcome, DataMigrationOutcome::Migrated { .. })
    }

    /// The legacy source, when one was involved.
    pub fn source(&self) -> Option<&Path> {
        match &self.outcome {
            DataMigrationOutcome::NothingToMigrate { .. } => None,
            DataMigrationOutcome::AlreadyMigrated { source, .. }
            | DataMigrationOutcome::Migrated { source, .. } => Some(source),
        }
    }

    /// The target data root.
    pub fn target(&self) -> &Path {
        match &self.outcome {
            DataMigrationOutcome::NothingToMigrate { target }
            | DataMigrationOutcome::AlreadyMigrated { target, .. }
            | DataMigrationOutcome::Migrated { target, .. } => target,
        }
    }

    /// Keep the migrated tree. Consumes the transaction so a later rollback cannot remove a tree
    /// the caller has already accepted.
    pub fn finalize(self) {}

    /// Undo a [`DataMigrationOutcome::Migrated`] commit: remove the new tree and recreate an
    /// initially empty target directory. No-op for the other outcomes.
    ///
    /// The legacy source was never modified, so it remains the authoritative copy.
    pub fn rollback(self) -> Result<(), String> {
        let DataMigrationOutcome::Migrated { target, .. } = &self.outcome else {
            return Ok(());
        };
        match fs::remove_dir_all(target) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!(
                    "cannot remove the rolled-back data directory {}: {error}",
                    target.display()
                ))
            }
        }
        if self.target_existed_empty {
            fs::create_dir_all(target).map_err(|error| {
                format!(
                    "cannot restore the empty data directory {} after rollback: {error}",
                    target.display()
                )
            })?;
        }
        Ok(())
    }
}

/// Migrate a legacy data directory into `<install>\data` (or any explicit target).
///
/// Preconditions: the device service is stopped, so the source is quiescent. The steps are:
///
/// 1. source absent → [`DataMigrationOutcome::NothingToMigrate`], touching nothing;
/// 2. target already has a layout marker → [`DataMigrationOutcome::AlreadyMigrated`], touching
///    nothing (idempotent retry, including after a crash between commit and cleanup);
/// 3. target non-empty without a marker → refusal; existing data is never overwritten or merged;
/// 4. preflight: walk the source (refusing symlinks/unsupported entries), sum its bytes and
///    require free space on the target volume;
/// 5. copy into a protected staging sibling, write the marker, verify every file's size and
///    SHA-256 and the exact tree shape;
/// 6. atomically rename the staging directory into place (an empty target directory is removed
///    first). The legacy source is left intact as the rollback/backup copy.
///
/// Any failure before the rename removes the staging directory and leaves source and target as
/// they were. The returned [`DataMigration`] can be rolled back if later service steps fail.
pub fn migrate_data_dir(
    source: &Path,
    target: &Path,
    host: &dyn DataMigrationHost,
) -> Result<DataMigration, String> {
    if !source.exists() {
        return Ok(DataMigration {
            outcome: DataMigrationOutcome::NothingToMigrate {
                target: target.to_path_buf(),
            },
            target_existed_empty: false,
        });
    }
    let source_meta = fs::metadata(source).map_err(|error| {
        format!(
            "cannot inspect the legacy data directory {}: {error}",
            source.display()
        )
    })?;
    if !source_meta.is_dir() {
        return Err(format!(
            "the legacy data path {} is not a directory",
            source.display()
        ));
    }

    let source_abs = absolutize(source)?;
    let target_abs = absolutize(target)?;
    if paths_overlap(&source_abs, &target_abs) {
        return Err(format!(
            "the legacy data directory {} and the target {} overlap; refusing to migrate a tree \
             into or out of itself",
            source_abs.display(),
            target_abs.display()
        ));
    }

    let target_existed_empty = match fs::metadata(target) {
        Ok(meta) => {
            if !meta.is_dir() {
                return Err(format!(
                    "the target data path {} exists and is not a directory",
                    target.display()
                ));
            }
            if read_layout_marker(target)?.is_some() {
                return Ok(DataMigration {
                    outcome: DataMigrationOutcome::AlreadyMigrated {
                        source: source.to_path_buf(),
                        target: target.to_path_buf(),
                    },
                    target_existed_empty: false,
                });
            }
            let mut entries = fs::read_dir(target).map_err(|error| {
                format!(
                    "cannot read the target data directory {}: {error}",
                    target.display()
                )
            })?;
            if entries.next().is_some() {
                return Err(format!(
                    "both the legacy data directory {} and the target {} exist; the target has no \
                     {LAYOUT_MARKER} marker, so it is never overwritten or merged",
                    source.display(),
                    target.display()
                ));
            }
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => {
            return Err(format!(
                "cannot inspect the target data directory {}: {error}",
                target.display()
            ))
        }
    };

    let mut entries = Vec::new();
    let mut stats = TreeStats::default();
    collect_tree(&source_abs, &mut entries, &mut stats, 0)?;

    let parent = target_abs.parent().ok_or_else(|| {
        format!(
            "the target data directory {} has no parent directory",
            target_abs.display()
        )
    })?;
    let existing_ancestor = nearest_existing(parent);
    let available = host.available_space(&existing_ancestor)?;
    let required = stats.bytes.saturating_add(FREE_SPACE_MARGIN);
    if available < required {
        return Err(format!(
            "not enough free space to migrate {} to {}: {required} bytes needed (including \
             {FREE_SPACE_MARGIN} bytes margin), {available} bytes available on {}",
            source_abs.display(),
            target_abs.display(),
            existing_ancestor.display()
        ));
    }

    fs::create_dir_all(parent).map_err(|error| {
        format!(
            "cannot create the parent of the target data directory {}: {error}",
            target_abs.display()
        )
    })?;
    let staging = unique_staging_sibling(&target_abs)?;
    if let Err(error) = fs::create_dir_all(&staging) {
        return Err(format!(
            "cannot create the migration staging directory {}: {error}",
            staging.display()
        ));
    }
    let result = (|| -> Result<DataMigration, String> {
        host.protect_staging_dir(&staging)?;
        copy_entries(&source_abs, &staging, &entries)?;
        let marker = LayoutMarker {
            schema: LAYOUT_SCHEMA,
            layout: LAYOUT_NAME.to_string(),
            migrated_from: Some(source_abs.to_string_lossy().into_owned()),
            migrated_at_ms: Some(now_ms()),
            files: Some(stats.files),
            bytes: Some(stats.bytes),
        };
        let marker_bytes = serde_json::to_vec_pretty(&marker)
            .map_err(|error| format!("cannot encode the data-layout marker: {error}"))?;
        write_atomic_bytes(&staging.join(LAYOUT_MARKER), &marker_bytes).map_err(|error| {
            format!(
                "cannot write the data-layout marker into {}: {error}",
                staging.display()
            )
        })?;
        verify_copied_tree(&source_abs, &staging, &entries, &stats)?;
        if let Err(error) = sync_dir(&staging) {
            eprintln!(
                "launch: warning: cannot flush the migration staging directory {}: {error}",
                staging.display()
            );
        }
        if target_existed_empty {
            fs::remove_dir(&target_abs).map_err(|error| {
                format!(
                    "cannot replace the empty target data directory {}: {error}",
                    target_abs.display()
                )
            })?;
        }
        if let Err(error) = fs::rename(&staging, &target_abs) {
            if target_existed_empty {
                let _ = fs::create_dir_all(&target_abs);
            }
            return Err(format!(
                "cannot install the migrated data directory at {}: {error}",
                target_abs.display()
            ));
        }
        if let Err(error) = sync_dir(parent) {
            eprintln!(
                "launch: warning: cannot flush the parent of the migrated data directory {}: {error}",
                target_abs.display()
            );
        }
        Ok(DataMigration {
            outcome: DataMigrationOutcome::Migrated {
                source: source.to_path_buf(),
                target: target.to_path_buf(),
                files: stats.files,
                bytes: stats.bytes,
            },
            target_existed_empty,
        })
    })();
    if result.is_err() {
        if let Err(error) = fs::remove_dir_all(&staging) {
            if error.kind() != std::io::ErrorKind::NotFound {
                eprintln!(
                    "launch: warning: cannot remove the failed migration staging directory {}: {error}",
                    staging.display()
                );
            }
        }
    }
    result
}

/// The bytes and file count of a tree.
#[derive(Default)]
struct TreeStats {
    files: u64,
    bytes: u64,
}

struct TreeEntry {
    relative: PathBuf,
    is_dir: bool,
    size: u64,
}

/// Walk `root`, collecting entries in deterministic name order and refusing symlinks/unsupported
/// entries so a migration cannot follow a link out of the tree.
fn collect_tree(
    root: &Path,
    entries: &mut Vec<TreeEntry>,
    stats: &mut TreeStats,
    depth: usize,
) -> Result<(), String> {
    collect_dir(root, root, Path::new(""), entries, stats, depth)
}

fn collect_dir(
    root: &Path,
    directory: &Path,
    relative: &Path,
    entries: &mut Vec<TreeEntry>,
    stats: &mut TreeStats,
    depth: usize,
) -> Result<(), String> {
    const MAX_DEPTH: usize = 64;
    if depth > MAX_DEPTH {
        return Err(format!(
            "the legacy data directory {} is nested more than {MAX_DEPTH} levels deep",
            root.display()
        ));
    }
    let mut children: Vec<fs::DirEntry> = fs::read_dir(directory)
        .map_err(|error| format!("cannot read {}: {error}", directory.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("cannot read {}: {error}", directory.display()))?;
    children.sort_by_key(|entry| entry.file_name());
    for entry in children {
        let path = entry.path();
        let child_relative = relative.join(entry.file_name());
        let file_type = entry
            .file_type()
            .map_err(|error| format!("cannot inspect {}: {error}", path.display()))?;
        if file_type.is_symlink() {
            return Err(format!(
                "refusing to migrate the symbolic link {}; a data migration copies regular files \
                 and directories only",
                path.display()
            ));
        }
        if file_type.is_dir() {
            entries.push(TreeEntry {
                relative: child_relative.clone(),
                is_dir: true,
                size: 0,
            });
            collect_dir(root, &path, &child_relative, entries, stats, depth + 1)?;
        } else if file_type.is_file() {
            let size = entry
                .metadata()
                .map_err(|error| format!("cannot inspect {}: {error}", path.display()))?
                .len();
            entries.push(TreeEntry {
                relative: child_relative,
                is_dir: false,
                size,
            });
            stats.files += 1;
            stats.bytes = stats.bytes.saturating_add(size);
        } else {
            return Err(format!(
                "refusing to migrate the unsupported filesystem entry {}; a data migration copies \
                 regular files and directories only",
                path.display()
            ));
        }
    }
    Ok(())
}

fn copy_entries(source: &Path, staging: &Path, entries: &[TreeEntry]) -> Result<(), String> {
    for entry in entries {
        let from = source.join(&entry.relative);
        let to = staging.join(&entry.relative);
        if entry.is_dir {
            fs::create_dir_all(&to).map_err(|error| {
                format!(
                    "cannot create the migrated directory {}: {error}",
                    to.display()
                )
            })?;
        } else {
            copy_file_synced(&from, &to).map_err(|error| {
                format!(
                    "cannot copy the legacy data file {} to {}: {error}",
                    from.display(),
                    to.display()
                )
            })?;
        }
    }
    Ok(())
}

/// Verify the copied tree byte-for-byte and confirm its shape is exactly the source tree plus the
/// marker. This is deliberately a second read of both sides: a copy routine that silently
/// truncated, skipped or invented an entry is a failed migration, not a warning.
fn verify_copied_tree(
    source: &Path,
    staging: &Path,
    expected: &[TreeEntry],
    stats: &TreeStats,
) -> Result<(), String> {
    let mut found = Vec::new();
    let mut found_stats = TreeStats::default();
    collect_tree(staging, &mut found, &mut found_stats, 0)?;

    for entry in expected {
        let path = staging.join(&entry.relative);
        if entry.is_dir {
            if !path.is_dir() {
                return Err(format!(
                    "the copied tree is missing the directory {}",
                    path.display()
                ));
            }
        } else {
            let copied = fs::metadata(&path).map_err(|error| {
                format!(
                    "the copied tree is missing the file {}: {error}",
                    path.display()
                )
            })?;
            if !copied.is_file() || copied.len() != entry.size {
                return Err(format!(
                    "the copied file {} has {} bytes, the source has {}",
                    path.display(),
                    copied.len(),
                    entry.size
                ));
            }
            let from = source.join(&entry.relative);
            let source_hash = crate::sha256_file(&from).map_err(|error| {
                format!(
                    "cannot hash the source file {} for verification: {error}",
                    from.display()
                )
            })?;
            let copied_hash = crate::sha256_file(&path).map_err(|error| {
                format!(
                    "cannot hash the copied file {} for verification: {error}",
                    path.display()
                )
            })?;
            if !source_hash.eq_ignore_ascii_case(&copied_hash) {
                return Err(format!(
                    "the copied file {} hashes to {copied_hash}, the source {} hashes to {source_hash}",
                    path.display(),
                    from.display()
                ));
            }
        }
    }

    let mut expected_names: Vec<&Path> = expected
        .iter()
        .map(|entry| entry.relative.as_path())
        .collect();
    expected_names.push(Path::new(LAYOUT_MARKER));
    let mut found_names: Vec<&Path> = found.iter().map(|entry| entry.relative.as_path()).collect();
    expected_names.sort();
    found_names.sort();
    if expected_names != found_names {
        return Err(format!(
            "the copied tree does not match the source tree (expected {} entries plus the marker, \
             found {} entries): expected {expected_names:?}, found {found_names:?}",
            expected.len(),
            found.len()
        ));
    }
    let marker_bytes = fs::metadata(staging.join(LAYOUT_MARKER))
        .map_err(|error| {
            format!(
                "the copied tree is missing the layout marker {}: {error}",
                staging.join(LAYOUT_MARKER).display()
            )
        })?
        .len();
    if found_stats.files != stats.files.saturating_add(1)
        || found_stats.bytes != stats.bytes.saturating_add(marker_bytes)
    {
        return Err(format!(
            "the copied tree has {} files / {} bytes, the source plus marker should have {} files / {} bytes",
            found_stats.files, found_stats.bytes, stats.files, stats.bytes
        ));
    }
    Ok(())
}

/// A unique staging directory beside `target` on the same volume, so the commit is one rename.
fn unique_staging_sibling(target: &Path) -> Result<PathBuf, String> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let parent = target.parent().ok_or_else(|| {
        format!(
            "the target data directory {} has no parent directory",
            target.display()
        )
    })?;
    let name = target
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            format!(
                "the target data directory {} has no usable name",
                target.display()
            )
        })?;
    for _ in 0..64 {
        let nonce = NEXT.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(
            ".{name}.migrating-{}-{}-{nonce}",
            std::process::id(),
            now_ms()
        ));
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(format!(
        "cannot reserve a migration staging directory beside {}",
        target.display()
    ))
}

fn absolutize(path: &Path) -> Result<PathBuf, String> {
    std::path::absolute(path).map_err(|error| {
        format!(
            "cannot resolve the absolute path {}: {error}",
            path.display()
        )
    })
}

/// Whether two resolved paths are equal or one contains the other.
fn paths_overlap(left: &Path, right: &Path) -> bool {
    let left: Vec<Component<'_>> = left.components().collect();
    let right: Vec<Component<'_>> = right.components().collect();
    let shorter = left.len().min(right.len());
    (0..shorter).all(|index| components_equal(&left[index], &right[index]))
}

fn components_equal(left: &Component<'_>, right: &Component<'_>) -> bool {
    #[cfg(windows)]
    {
        left.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&right.as_os_str().to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

fn nearest_existing(path: &Path) -> PathBuf {
    let mut current = path.to_path_buf();
    while !current.exists() {
        match current.parent() {
            Some(parent) if parent != current => current = parent.to_path_buf(),
            _ => break,
        }
    }
    current
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(tag: &str) -> TestDir {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "summrise-data-layout-{}-{}-{tag}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create the test root");
            TestDir(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct TestHost {
        available: u64,
        protected: RefCell<Vec<PathBuf>>,
    }

    impl TestHost {
        fn with_space(available: u64) -> TestHost {
            TestHost {
                available,
                protected: RefCell::new(Vec::new()),
            }
        }
    }

    impl DataMigrationHost for TestHost {
        fn available_space(&self, _path: &Path) -> Result<u64, String> {
            Ok(self.available)
        }

        fn protect_staging_dir(&self, path: &Path) -> Result<(), String> {
            self.protected.borrow_mut().push(path.to_path_buf());
            Ok(())
        }
    }

    fn write(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, bytes).expect("write file");
    }

    fn legacy_tree(root: &Path) -> Vec<(&'static str, &'static [u8])> {
        vec![
            ("state.json", b"{\"version\":\"0.3.274\"}"),
            ("token", b"a-token\n"),
            ("identity.key", b"an-identity"),
            ("workspace/notes.txt", b"keep this workspace file"),
            (
                "chrome-profile/Default/Cookies",
                b"session cookie bytes that must survive",
            ),
            ("events.jsonl", b"{\"kind\":\"boot\"}\n"),
        ]
    }

    fn make_legacy(root: &Path) -> Vec<(&'static str, &'static [u8])> {
        let files = legacy_tree(root);
        for (relative, bytes) in &files {
            write(&root.join(relative), bytes);
        }
        files
    }

    #[test]
    fn the_default_data_root_is_under_the_install_directory() {
        let install = Path::new(r"C:\Program Files\Summrise");
        assert_eq!(default_data_dir(install), install.join(DATA_DIR_NAME));
        let config = crate::parse_config(&[], install, None).expect("the launcher's defaults");
        assert_eq!(
            config.data,
            default_data_dir(install),
            "the launcher default and the layout constant cannot disagree"
        );
        assert_eq!(LEGACY_DATA_DIR, r"C:\ProgramData\Summrise");
        assert_eq!(
            Path::new(PUBLIC_POINTER_DIR).join(PUBLIC_PORT_FILE),
            Path::new(PUBLIC_POINTER_DIR).join("device.port")
        );
        assert_eq!(
            Path::new(PUBLIC_POINTER_DIR).join(PUBLIC_TOKEN_FILE),
            Path::new(PUBLIC_POINTER_DIR).join("helper.token")
        );
    }

    #[test]
    fn migration_copies_session_and_browser_data_verifies_and_marks_the_root() {
        let dir = TestDir::new("migrate");
        let source = dir.path().join("ProgramData-Summrise");
        let target = dir.path().join("install").join("data");
        let files = make_legacy(&source);
        let source_bytes: u64 = files.iter().map(|(_, bytes)| bytes.len() as u64).sum();
        let host = TestHost::with_space(16 * 1024 * 1024);

        let migration = migrate_data_dir(&source, &target, &host).expect("the migration succeeds");
        assert!(migration.migrated());
        assert!(matches!(
            migration.outcome(),
            DataMigrationOutcome::Migrated { files: 6, .. }
        ));
        let DataMigrationOutcome::Migrated {
            files: count,
            bytes,
            source: reported_source,
            target: reported_target,
        } = migration.outcome()
        else {
            unreachable!()
        };
        assert_eq!(*count, 6);
        assert_eq!(*bytes, source_bytes);
        assert_eq!(reported_source, &source);
        assert_eq!(reported_target, &target);
        assert_eq!(migration.source(), Some(source.as_path()));
        assert_eq!(migration.target(), target.as_path());

        for (relative, bytes) in &files {
            assert_eq!(
                fs::read(target.join(relative)).expect("the copied file"),
                *bytes,
                "{relative} survives the migration byte-for-byte"
            );
        }
        let marker = read_layout_marker(&target)
            .expect("the marker is readable")
            .expect("the marker exists");
        assert_eq!(marker.schema, LAYOUT_SCHEMA);
        assert_eq!(marker.layout, LAYOUT_NAME);
        assert_eq!(
            marker.migrated_from.as_deref(),
            Some(source.to_string_lossy().as_ref())
        );
        assert_eq!(marker.files, Some(6));
        assert_eq!(marker.bytes, Some(source_bytes));
        assert_eq!(host.protected.borrow().len(), 1);
        assert_eq!(host.protected.borrow()[0].parent(), target.parent());
        let protected_name = host.protected.borrow()[0]
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_string();
        assert!(
            protected_name.starts_with(".data.migrating-"),
            "the staging directory beside the target is what gets protected: {protected_name}"
        );
        for (relative, bytes) in &files {
            assert_eq!(
                fs::read(source.join(relative)).expect("the legacy source stays intact"),
                *bytes,
                "the migration never modifies the legacy source"
            );
        }
        assert!(!source.join(LAYOUT_MARKER).exists());
    }

    #[test]
    fn a_second_migration_is_an_idempotent_no_op() {
        let dir = TestDir::new("idempotent");
        let source = dir.path().join("legacy");
        let target = dir.path().join("install").join("data");
        make_legacy(&source);
        let host = TestHost::with_space(16 * 1024 * 1024);
        migrate_data_dir(&source, &target, &host).expect("first migration");
        let marker_before = fs::read(layout_marker_path(&target)).expect("marker");

        let second = migrate_data_dir(&source, &target, &host).expect("second migration");
        assert!(matches!(
            second.outcome(),
            DataMigrationOutcome::AlreadyMigrated { .. }
        ));
        assert!(!second.migrated());
        assert_eq!(
            fs::read(layout_marker_path(&target)).expect("marker"),
            marker_before,
            "the second run does not rewrite the marker or the data"
        );
        assert_eq!(
            host.protected.borrow().len(),
            1,
            "the no-op run copies and protects nothing"
        );
        second.finalize();
    }

    #[test]
    fn a_non_empty_target_without_a_layout_marker_is_never_overwritten() {
        let dir = TestDir::new("conflict");
        let source = dir.path().join("legacy");
        let target = dir.path().join("install").join("data");
        make_legacy(&source);
        write(&target.join("state.json"), b"the existing target's state");
        write(
            &target.join("workspace/keep.txt"),
            b"the existing workspace",
        );
        let host = TestHost::with_space(16 * 1024 * 1024);

        let error = migrate_data_dir(&source, &target, &host)
            .err()
            .expect("a conflicting target is refused");
        assert!(error.contains("never overwritten or merged"), "{error}");
        assert_eq!(
            fs::read(target.join("state.json")).expect("target state"),
            b"the existing target's state"
        );
        assert_eq!(
            fs::read(target.join("workspace/keep.txt")).expect("target workspace"),
            b"the existing workspace"
        );
        assert!(!layout_marker_path(&target).exists());
        assert!(host.protected.borrow().is_empty());
        assert!(source.join("state.json").is_file());
    }

    #[test]
    fn an_empty_target_directory_is_replaced_by_the_migrated_tree() {
        let dir = TestDir::new("empty-target");
        let source = dir.path().join("legacy");
        let target = dir.path().join("install").join("data");
        make_legacy(&source);
        fs::create_dir_all(&target).expect("an empty target directory");
        let host = TestHost::with_space(16 * 1024 * 1024);

        let migration = migrate_data_dir(&source, &target, &host).expect("empty target migrates");
        assert!(migration.migrated());
        assert!(read_layout_marker(&target).expect("marker").is_some());
        assert!(target.join("workspace/notes.txt").is_file());
        migration.finalize();
    }

    #[test]
    fn insufficient_free_space_refuses_before_copying() {
        let dir = TestDir::new("space");
        let source = dir.path().join("legacy");
        let target = dir.path().join("install").join("data");
        make_legacy(&source);
        let host = TestHost::with_space(1024);

        let error = migrate_data_dir(&source, &target, &host)
            .err()
            .expect("a full volume is refused");
        assert!(error.contains("not enough free space"), "{error}");
        assert!(!target.exists(), "no target was created");
        assert!(
            host.protected.borrow().is_empty(),
            "nothing was staged or protected"
        );
        assert!(!dir.path().join("install").join("data").exists());
        // No `.data.migrating-*` staging debris is left behind.
        if let Ok(entries) = fs::read_dir(dir.path().join("install")) {
            assert_eq!(
                entries.count(),
                0,
                "no staging debris after preflight refusal"
            );
        }
    }

    #[test]
    fn rollback_removes_the_new_tree_and_restores_the_target_shape() {
        let dir = TestDir::new("rollback");
        let source = dir.path().join("legacy");
        let target = dir.path().join("install").join("data");
        make_legacy(&source);
        let host = TestHost::with_space(16 * 1024 * 1024);

        // Target did not exist before migration.
        let migration = migrate_data_dir(&source, &target, &host).expect("migration");
        migration.rollback().expect("rollback");
        assert!(!target.exists(), "a created target is removed by rollback");
        assert!(
            source.join("state.json").is_file(),
            "legacy source is intact"
        );

        // Target existed as an empty directory before migration.
        fs::create_dir_all(&target).expect("empty target");
        let migration = migrate_data_dir(&source, &target, &host).expect("migration");
        assert!(target.join("state.json").is_file());
        migration.rollback().expect("rollback");
        assert!(target.is_dir(), "the pre-existing empty target is restored");
        assert_eq!(
            fs::read_dir(&target).expect("empty target").count(),
            0,
            "the restored target is empty again"
        );
    }

    #[test]
    fn a_missing_legacy_source_is_a_no_op() {
        let dir = TestDir::new("no-source");
        let source = dir.path().join("never-installed");
        let target = dir.path().join("install").join("data");
        let host = TestHost::with_space(16 * 1024 * 1024);
        let migration = migrate_data_dir(&source, &target, &host).expect("missing source is fine");
        assert!(matches!(
            migration.outcome(),
            DataMigrationOutcome::NothingToMigrate { .. }
        ));
        assert!(!target.exists());
        assert!(host.protected.borrow().is_empty());
    }

    #[test]
    fn a_legacy_directory_inside_the_target_or_vice_versa_is_refused() {
        let dir = TestDir::new("overlap");
        let host = TestHost::with_space(16 * 1024 * 1024);
        let source = dir.path().join("install");
        make_legacy(&source);
        let target = source.join("data");
        let error = migrate_data_dir(&source, &target, &host)
            .err()
            .expect("overlapping paths are refused");
        assert!(error.contains("overlap"), "{error}");
        assert!(!target.exists());
    }

    #[test]
    fn verification_rejects_a_tampered_or_incomplete_copy() {
        let dir = TestDir::new("verify");
        let source = dir.path().join("legacy");
        let staging = dir.path().join("staging");
        make_legacy(&source);
        let mut entries = Vec::new();
        let mut stats = TreeStats::default();
        collect_tree(&source, &mut entries, &mut stats, 0).expect("source tree");
        copy_entries(&source, &staging, &entries).expect("copy tree");
        write(&staging.join(LAYOUT_MARKER), b"{\"schema\":1}");
        verify_copied_tree(&source, &staging, &entries, &stats).expect("clean copy verifies");

        write(&staging.join("workspace/notes.txt"), b"tampered");
        let error = verify_copied_tree(&source, &staging, &entries, &stats)
            .err()
            .expect("tampered copy is refused");
        assert!(
            error.contains("hashes to") || error.contains("bytes"),
            "{error}"
        );

        fs::remove_file(staging.join("workspace/notes.txt")).expect("remove");
        let error = verify_copied_tree(&source, &staging, &entries, &stats)
            .err()
            .expect("missing file is refused");
        assert!(error.contains("missing the file"), "{error}");

        write(
            &staging.join("workspace/notes.txt"),
            b"keep this workspace file",
        );
        write(&staging.join("unexpected.txt"), b"extra");
        let error = verify_copied_tree(&source, &staging, &entries, &stats)
            .err()
            .expect("extra file is refused");
        assert!(error.contains("does not match the source tree"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_in_the_legacy_tree_is_refused_before_writing() {
        use std::os::unix::fs::symlink;

        let dir = TestDir::new("symlink");
        let source = dir.path().join("legacy");
        let target = dir.path().join("install").join("data");
        make_legacy(&source);
        symlink("/etc/passwd", source.join("escape")).expect("create a symlink");
        let host = TestHost::with_space(16 * 1024 * 1024);
        let error = migrate_data_dir(&source, &target, &host)
            .err()
            .expect("a symlink is refused");
        assert!(error.contains("symbolic link"), "{error}");
        assert!(!target.exists());
        assert!(host.protected.borrow().is_empty());
    }

    #[test]
    fn a_fresh_layout_marker_is_written_once_and_kept() {
        let dir = TestDir::new("marker");
        let data = dir.path().join("data");
        assert!(ensure_layout_marker(&data).expect("write marker"));
        let marker = read_layout_marker(&data)
            .expect("read marker")
            .expect("marker exists");
        assert_eq!(marker.schema, LAYOUT_SCHEMA);
        assert_eq!(marker.layout, LAYOUT_NAME);
        assert_eq!(marker.migrated_from, None);
        assert!(!ensure_layout_marker(&data).expect("second call"));

        fs::write(layout_marker_path(&data), b"not json").expect("corrupt marker");
        let error = ensure_layout_marker(&data)
            .err()
            .expect("a corrupt marker is refused");
        assert!(error.contains("not valid JSON"), "{error}");
    }
}

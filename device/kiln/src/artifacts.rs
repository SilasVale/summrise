//! Immutable artifact collection and SHA-256 manifests.
//!
//! After a build script exits successfully, Kiln copies every configured
//! artifact into a job-owned directory before the job may be recorded as
//! succeeded. Copies are regular files with owner-only permissions; the
//! manifest is written atomically and synced to disk before it is visible.
//! Only relative paths leave this module — no host path ever reaches an
//! error message or a manifest.

use std::collections::HashSet;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::cli::contained_file;
use crate::{JobRecord, ProjectConfig};

/// The directory, inside a job, that owns the immutable artifact copies.
pub const ARTIFACTS_DIRECTORY: &str = "artifacts";
/// The manifest file written after all copies are durable.
pub const MANIFEST_FILE: &str = "manifest.json";

/// Hard cap on matched artifacts. Crossing it refuses the whole collection.
const MAX_MATCHES: usize = 1000;
/// Bounds for the read_dir walker. Both refuse rather than truncate.
const MAX_DEPTH: usize = 64;
const MAX_VISITED: usize = 100_000;
const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_RELATIVE_BYTES: usize = 512;
/// Hard bound on a manifest read-back, independent of the per-file cap.
const MAX_MANIFEST_BYTES: u64 = 8 * 1024 * 1024;

/// A typed artifact-collection failure. Display text is safe: it never
/// contains a host path, file name, argument, or secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArtifactError {
    /// The project root or job store is unavailable.
    Unavailable,
    /// A configured glob escapes the project root or is malformed.
    PathEscape,
    /// A matched file escapes the project root or is not a regular file.
    UnsafeFile,
    /// More than 1000 files matched; the collection was refused.
    TooMany,
    /// No file matched and `allow_empty_artifacts` is false.
    NoArtifacts,
    /// A file exceeds the supported size or a path exceeds its bound.
    Oversized,
    /// Reading, copying, hashing, or syncing failed.
    Io,
    /// The store root is unset, or a second call tried to change it.
    StoreUnconfigured,
    /// The job has no durable artifact manifest.
    NoManifest,
    /// The manifest is unreadable, oversized, or malformed.
    InvalidManifest,
}

impl ArtifactError {
    /// A stable, closed identifier suitable for a typed refusal.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unavailable => "artifacts_unavailable",
            Self::PathEscape => "path_escape",
            Self::UnsafeFile => "unsafe_artifact",
            Self::TooMany => "too_many_artifacts",
            Self::NoArtifacts => "no_artifacts",
            Self::Oversized => "artifact_too_large",
            Self::Io => "artifact_io",
            Self::StoreUnconfigured => "store_unconfigured",
            Self::NoManifest => "artifacts_missing",
            Self::InvalidManifest => "artifacts_invalid",
        }
    }
}

impl fmt::Display for ArtifactError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Unavailable => "artifact source or destination is unavailable",
            Self::PathEscape => "configured artifact path escapes the project root",
            Self::UnsafeFile => "artifact is not a contained regular file",
            Self::TooMany => "artifact listing exceeds the configured cap",
            Self::NoArtifacts => "no artifact matched the configured patterns",
            Self::Oversized => "artifact exceeds the supported size",
            Self::Io => "artifact storage is unavailable",
            Self::StoreUnconfigured => "artifact store root is unavailable or already configured",
            Self::NoManifest => "the job has no artifact manifest",
            Self::InvalidManifest => "the artifact manifest is invalid",
        })
    }
}

impl std::error::Error for ArtifactError {}

/// One durable artifact entry. Paths are relative to the project root.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactEntry {
    /// Slash-separated path relative to the project root.
    pub relative_path: String,
    /// Length of the copied file in bytes.
    pub len: u64,
    /// Lowercase SHA-256 hexadecimal digest of the copied bytes.
    pub sha256: String,
}

/// The manifest written into the job's artifact directory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactManifest {
    pub entries: Vec<ArtifactEntry>,
}

/// The process-wide job-store root. Configured at most once per process; a
/// second call naming a different root is refused so a late reconfiguration
/// cannot retarget in-flight [`collect_artifacts`] calls. Production should
/// prefer [`collect_artifacts_into`] with an explicit root and avoid this
/// global entirely.
static STORE_ROOT: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Configures the root used by [`collect_artifacts`] to find job storage.
///
/// Idempotent for the same canonical root; refuses a different root.
pub fn set_store_root(root: impl Into<PathBuf>) -> Result<(), ArtifactError> {
    let root = root.into();
    let canonical = fs::canonicalize(&root).map_err(|_| ArtifactError::Unavailable)?;
    if !fs::metadata(&canonical)
        .map(|metadata| metadata.is_dir())
        .unwrap_or(false)
    {
        return Err(ArtifactError::Unavailable);
    }
    // Compare-and-set under a single lock acquisition: a concurrent caller can
    // never observe an unconfigured root between a check and the store, and a
    // root, once set, can never be replaced.
    let mut guard = STORE_ROOT.lock().map_err(|_| ArtifactError::Io)?;
    match guard.as_ref() {
        None => {
            *guard = Some(canonical);
            Ok(())
        }
        Some(configured) if *configured == canonical => Ok(()),
        Some(_) => Err(ArtifactError::StoreUnconfigured),
    }
}

/// Returns the artifact directory for one job under the given store root.
pub fn artifacts_dir(store_root: &Path, job_id: &str) -> PathBuf {
    store_root
        .join("jobs")
        .join(job_id)
        .join(ARTIFACTS_DIRECTORY)
}

/// Reads the durable manifest a job owns. The job id is validated before any
/// path is touched, the manifest itself must be a regular file (never a
/// symlink or a directory), the read is bounded, unknown fields are refused,
/// and every entry is revalidated before it can be published. No error
/// message contains a host path, a file name, or the manifest contents.
pub fn read_manifest(store_root: &Path, job_id: &str) -> Result<ArtifactManifest, ArtifactError> {
    if !valid_job_id(job_id) {
        return Err(ArtifactError::NoManifest);
    }
    let path = artifacts_dir(store_root, job_id).join(MANIFEST_FILE);
    // symlink_metadata inspects the link itself: a manifest retargeted outside
    // the job's artifact directory is refused rather than followed.
    let metadata = fs::symlink_metadata(&path).map_err(|_| ArtifactError::NoManifest)?;
    if !metadata.file_type().is_file() || metadata.len() > MAX_MANIFEST_BYTES {
        return Err(ArtifactError::InvalidManifest);
    }
    let bytes = fs::read(&path).map_err(|_| ArtifactError::NoManifest)?;
    let manifest: ArtifactManifest =
        serde_json::from_slice(&bytes).map_err(|_| ArtifactError::InvalidManifest)?;
    validate_entries(&manifest)?;
    verify_entry_bytes(store_root, job_id, &manifest)?;
    Ok(manifest)
}

/// Revalidates every manifest entry with the same bounds the collector and
/// the MCP boundary enforce. V1 never truncates a collection, so any
/// deviation is a refusal rather than a filtered result.
fn validate_entries(manifest: &ArtifactManifest) -> Result<(), ArtifactError> {
    let invalid = || ArtifactError::InvalidManifest;
    if manifest.entries.len() > MAX_MATCHES {
        return Err(invalid());
    }
    let mut seen = HashSet::with_capacity(manifest.entries.len());
    for entry in &manifest.entries {
        let relative = &entry.relative_path;
        if relative.is_empty()
            || relative.len() > MAX_RELATIVE_BYTES
            || relative.starts_with('/')
            || relative.contains('\\')
            || relative.split('/').any(|part| part == "." || part == "..")
        {
            return Err(invalid());
        }
        if entry.len > MAX_FILE_BYTES {
            return Err(invalid());
        }
        if entry.sha256.len() != 64
            || !entry
                .sha256
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(invalid());
        }
        if !seen.insert(relative.as_str()) {
            return Err(invalid());
        }
    }
    Ok(())
}

/// Re-hashes every copied entry against the digest in the manifest before a
/// read-back may publish it. This closes the parked copy-swap/symlink
/// cost-if-wrong: even if a stored copy is replaced after collection, a
/// non-regular entry, a wrong byte count, or a digest mismatch refuses the
/// whole manifest.
///
/// `validate_entries` has already proved each relative path is contained
/// (non-empty, slash-separated, no traversal or backslash), so joining it
/// onto the job's artifact directory cannot escape. `symlink_metadata`
/// inspects the entry itself rather than its target: a symlink — including
/// one retargeted outside the job directory — or a directory is refused.
/// The bounded read applies the collector's own `MAX_FILE_BYTES` cap. Every
/// failure maps to the same path-free `InvalidManifest` sentence; no host
/// path, file name, or digest is ever surfaced.
pub fn verify_entry_bytes(
    store_root: &Path,
    job_id: &str,
    manifest: &ArtifactManifest,
) -> Result<(), ArtifactError> {
    let invalid = || ArtifactError::InvalidManifest;
    if !valid_job_id(job_id) {
        return Err(invalid());
    }
    let base = artifacts_dir(store_root, job_id);
    for entry in &manifest.entries {
        let path = base.join(&entry.relative_path);
        let metadata = fs::symlink_metadata(&path).map_err(|_| invalid())?;
        if !metadata.file_type().is_file() {
            return Err(invalid());
        }
        if metadata.len() != entry.len {
            return Err(invalid());
        }
        let bytes = read_bounded(&path).map_err(|_| invalid())?;
        let digest = {
            let mut hasher = Sha256::new();
            hasher.update(&bytes);
            hex_lower(&hasher.finalize())
        };
        if digest != entry.sha256 {
            return Err(invalid());
        }
    }
    Ok(())
}

/// Copies all configured artifacts into job-owned storage and writes a
/// durable SHA-256 manifest. Refuses on every error; never truncates a
/// listing and never writes a partial manifest.
pub fn collect_artifacts(
    project: &ProjectConfig,
    job: &JobRecord,
) -> Result<ArtifactManifest, ArtifactError> {
    let store_root = {
        let guard = STORE_ROOT.lock().map_err(|_| ArtifactError::Io)?;
        guard.clone().ok_or(ArtifactError::StoreUnconfigured)?
    };
    collect_artifacts_into(project, job, &store_root)
}

/// Same as [`collect_artifacts`] with an explicit store root, for callers
/// that hold a `JobStore` and want to avoid process-wide state.
pub fn collect_artifacts_into(
    project: &ProjectConfig,
    job: &JobRecord,
    store_root: &Path,
) -> Result<ArtifactManifest, ArtifactError> {
    if !valid_job_id(&job.job_id) {
        return Err(ArtifactError::Unavailable);
    }
    let root = fs::canonicalize(&project.root).map_err(|_| ArtifactError::Unavailable)?;
    if !fs::metadata(&root)
        .map(|metadata| metadata.is_dir())
        .unwrap_or(false)
    {
        return Err(ArtifactError::Unavailable);
    }

    let patterns = parse_patterns(&project.artifact_globs)?;
    let mut matches = Vec::new();
    let mut visited = 0usize;
    walk(
        &root,
        Path::new(""),
        0,
        &patterns,
        &mut matches,
        &mut visited,
    )?;

    matches.sort();
    matches.dedup();
    if matches.len() > MAX_MATCHES {
        return Err(ArtifactError::TooMany);
    }
    if matches.is_empty() && !project.allow_empty_artifacts {
        return Err(ArtifactError::NoArtifacts);
    }

    let destination = artifacts_dir(store_root, &job.job_id);
    create_private_dir(&destination)?;

    let mut entries = Vec::with_capacity(matches.len());
    for relative in &matches {
        let source = contained_file(&root, relative).map_err(|error| {
            if error.code() == "path_escape" {
                ArtifactError::PathEscape
            } else {
                ArtifactError::UnsafeFile
            }
        })?;
        let bytes = read_bounded(&source)?;
        let digest = {
            let mut hasher = Sha256::new();
            hasher.update(&bytes);
            hex_lower(&hasher.finalize())
        };
        let target = destination.join(relative);
        if let Some(parent) = target.parent() {
            create_private_dir(parent)?;
        }
        write_private(&target, &bytes)?;
        entries.push(ArtifactEntry {
            relative_path: relative.clone(),
            len: bytes.len() as u64,
            sha256: digest,
        });
    }

    let manifest = ArtifactManifest { entries };
    let bytes = serde_json::to_vec(&manifest).map_err(|_| ArtifactError::Io)?;
    let manifest_path = destination.join(MANIFEST_FILE);
    let temporary = destination.join(format!("{MANIFEST_FILE}.tmp-{}", job.job_id));
    write_atomically(&temporary, &manifest_path, &bytes)?;
    Ok(manifest)
}

// ---------- path and glob handling ----------

/// Validates a configured glob and splits it into slash-separated segments.
fn parse_patterns(globs: &[String]) -> Result<Vec<Vec<String>>, ArtifactError> {
    if globs.len() > MAX_MATCHES {
        return Err(ArtifactError::TooMany);
    }
    let mut parsed = Vec::with_capacity(globs.len());
    for glob in globs {
        if glob.is_empty()
            || glob.len() > MAX_RELATIVE_BYTES
            || glob.chars().any(char::is_control)
            || glob.starts_with('/')
            || glob.starts_with('\\')
            || glob.as_bytes().get(1) == Some(&b':')
        {
            return Err(ArtifactError::PathEscape);
        }
        let path = Path::new(glob);
        for component in path.components() {
            match component {
                Component::Normal(_) | Component::CurDir => {}
                Component::ParentDir => return Err(ArtifactError::PathEscape),
                Component::RootDir | Component::Prefix(_) => return Err(ArtifactError::PathEscape),
            }
        }
        let split: Vec<String> = glob
            .split(['/', '\\'])
            .filter(|segment| !segment.is_empty() && *segment != ".")
            .map(str::to_owned)
            .collect();
        if split.is_empty() {
            return Err(ArtifactError::PathEscape);
        }
        parsed.push(split);
    }
    Ok(parsed)
}

/// Matches a relative path against any configured pattern.
fn matches_any(parts: &[String], patterns: &[Vec<String>]) -> bool {
    patterns
        .iter()
        .any(|pattern| match_segments(pattern, parts))
}

fn match_segments(pattern: &[String], path: &[String]) -> bool {
    if pattern.is_empty() {
        return path.is_empty();
    }
    if pattern[0] == "**" {
        // `**` matches zero or more whole segments.
        if match_segments(&pattern[1..], path) {
            return true;
        }
        return !path.is_empty() && match_segments(pattern, &path[1..]);
    }
    if path.is_empty() || !match_segment(&pattern[0], &path[0]) {
        return false;
    }
    match_segments(&pattern[1..], &path[1..])
}

fn match_segment(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let name: Vec<char> = name.chars().collect();
    segment_match(&pattern, &name)
}

fn segment_match(pattern: &[char], name: &[char]) -> bool {
    if pattern.is_empty() {
        return name.is_empty();
    }
    match pattern[0] {
        '*' => {
            // Collapse consecutive stars so recursion stays bounded.
            let mut next = 1;
            while next < pattern.len() && pattern[next] == '*' {
                next += 1;
            }
            segment_match(&pattern[next..], name)
                || (!name.is_empty() && segment_match(pattern, &name[1..]))
        }
        '?' => !name.is_empty() && segment_match(&pattern[1..], &name[1..]),
        literal => {
            !name.is_empty() && literal == name[0] && segment_match(&pattern[1..], &name[1..])
        }
    }
}

/// Bounded depth-first walk. Files are collected as relative paths; symlinked
/// directories are not followed, and symlinked files are validated later by
/// `contained_file`.
fn walk(
    root: &Path,
    relative: &Path,
    depth: usize,
    patterns: &[Vec<String>],
    matches: &mut Vec<String>,
    visited: &mut usize,
) -> Result<(), ArtifactError> {
    if depth > MAX_DEPTH || *visited >= MAX_VISITED {
        return Err(ArtifactError::TooMany);
    }
    *visited += 1;
    let directory = root.join(relative);
    let entries = fs::read_dir(&directory).map_err(|_| ArtifactError::Unavailable)?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| ArtifactError::Unavailable)?;
        let name = entry.file_name();
        let name = name.to_str().ok_or(ArtifactError::PathEscape)?;
        if name.len() > MAX_RELATIVE_BYTES {
            return Err(ArtifactError::Oversized);
        }
        names.push(name.to_owned());
    }
    names.sort();
    for name in names {
        let child_relative = relative.join(&name);
        let child = directory.join(&name);
        let metadata = fs::symlink_metadata(&child).map_err(|_| ArtifactError::Unavailable)?;
        let file_type = metadata.file_type();
        if file_type.is_dir() {
            walk(root, &child_relative, depth + 1, patterns, matches, visited)?;
        } else if file_type.is_file() || file_type.is_symlink() {
            let parts: Vec<String> = child_relative
                .components()
                .filter_map(|component| match component {
                    Component::Normal(value) => Some(value.to_string_lossy().into_owned()),
                    _ => None,
                })
                .collect();
            if matches_any(&parts, patterns) {
                let relative_path = child_relative
                    .to_str()
                    .ok_or(ArtifactError::PathEscape)?
                    .replace('\\', "/");
                // The reader and MCP bound the WHOLE relative path, not just a
                // single component. Refuse here so a collection can never
                // publish a manifest its own read-back would reject. This
                // happens before any copy or manifest write: no partial output.
                if relative_path.len() > MAX_RELATIVE_BYTES {
                    return Err(ArtifactError::Oversized);
                }
                matches.push(relative_path);
                if matches.len() > MAX_MATCHES {
                    return Err(ArtifactError::TooMany);
                }
            }
        }
    }
    Ok(())
}

// ---------- bounded reads, private writes, fsync ----------

fn read_bounded(path: &Path) -> Result<Vec<u8>, ArtifactError> {
    let metadata = fs::metadata(path).map_err(|_| ArtifactError::Unavailable)?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return Err(ArtifactError::Oversized);
    }
    fs::read(path).map_err(|_| ArtifactError::Io)
}

fn create_private_dir(path: &Path) -> Result<(), ArtifactError> {
    fs::create_dir_all(path).map_err(|_| ArtifactError::Io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|_| ArtifactError::Io)?;
    }
    Ok(())
}

fn create_private_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        options.mode(0o600);
    }
    options.open(path)
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<(), ArtifactError> {
    let mut file = create_private_file(path).map_err(|_| ArtifactError::Io)?;
    file.write_all(bytes).map_err(|_| ArtifactError::Io)?;
    file.sync_all().map_err(|_| ArtifactError::Io)
}

fn write_atomically(
    temporary: &Path,
    destination: &Path,
    bytes: &[u8],
) -> Result<(), ArtifactError> {
    let mut file = create_private_file(temporary).map_err(|_| ArtifactError::Io)?;
    file.write_all(bytes).map_err(|_| ArtifactError::Io)?;
    file.sync_all().map_err(|_| ArtifactError::Io)?;
    drop(file);
    #[cfg(windows)]
    if destination.exists() {
        fs::remove_file(destination).map_err(|_| ArtifactError::Io)?;
    }
    fs::rename(temporary, destination).map_err(|_| ArtifactError::Io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        fs::set_permissions(destination, fs::Permissions::from_mode(0o600))
            .map_err(|_| ArtifactError::Io)?;
    }
    sync_directory(destination)
}

fn sync_directory(path: &Path) -> Result<(), ArtifactError> {
    #[cfg(unix)]
    {
        let parent = path.parent().ok_or(ArtifactError::Io)?;
        File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(|_| ArtifactError::Io)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(HEX[(byte >> 4) as usize] as char);
        text.push(HEX[(byte & 0x0f) as usize] as char);
    }
    text
}

fn valid_job_id(job_id: &str) -> bool {
    job_id.len() == 33
        && job_id.starts_with('j')
        && job_id[1..]
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Portable owned-path fixture: no platform-specific filesystem imports,
    /// no process spawn, no Unix socket, no permission bits. It replaced the
    /// Unix-gated helper that made the Windows-target RED fail; the body was
    /// always platform-neutral.
    fn owned_artifact_root() -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "kiln-artifacts-unit-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    /// Read-back must refuse an entry whose copied bytes no longer match the
    /// manifest digest. Uses only an owned temp path: no process spawn, no
    /// Unix socket and no permission bits, so the same case compiles and runs
    /// on a Windows target. This is the portable counterpart of the Unix-only
    /// swap/symlink case in `tests/artifacts.rs`.
    #[test]
    fn verify_entry_bytes_refuses_a_digest_mismatch_on_an_owned_path() {
        let root = owned_artifact_root();
        let job_id = "j0123456789abcdef0123456789abcdef";
        let relative = "out/firmware.bin";
        let bytes = b"firmware-v1";

        let stored = artifacts_dir(&root, job_id).join(relative);
        fs::create_dir_all(stored.parent().unwrap()).unwrap();
        fs::write(&stored, bytes).unwrap();

        let manifest = ArtifactManifest {
            entries: vec![ArtifactEntry {
                relative_path: relative.to_owned(),
                len: bytes.len() as u64,
                sha256: "0".repeat(64),
            }],
        };
        assert_eq!(
            verify_entry_bytes(&root, job_id, &manifest),
            Err(ArtifactError::InvalidManifest)
        );
        let _ = fs::remove_dir_all(&root);
    }
}

//! The artifact error, the manifest it describes, the process-wide store root
//! and the validated read-back of a job's manifest.
//!
//! Split from `artifacts.rs` by cluster.

use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    hex_lower, read_bounded, valid_job_id, ARTIFACTS_DIRECTORY, MANIFEST_FILE, MAX_FILE_BYTES,
    MAX_MANIFEST_BYTES, MAX_MATCHES, MAX_RELATIVE_BYTES,
};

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
pub(super) static STORE_ROOT: Mutex<Option<PathBuf>> = Mutex::new(None);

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

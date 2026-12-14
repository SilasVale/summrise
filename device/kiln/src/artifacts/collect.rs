//! The collector: match the configured globs, walk the project within its bounds,
//! copy each artifact privately and atomically, and write the manifest.
//!
//! Split from `artifacts.rs` by cluster.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path};

use sha2::{Digest, Sha256};

use crate::cli::contained_file;
use crate::{JobRecord, ProjectConfig};

use super::{
    artifacts_dir, hex_lower, matches_any, parse_patterns, valid_job_id, ArtifactEntry,
    ArtifactError, ArtifactManifest, MANIFEST_FILE, MAX_DEPTH, MAX_FILE_BYTES, MAX_MATCHES,
    MAX_RELATIVE_BYTES, MAX_VISITED, STORE_ROOT,
};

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

pub(super) fn read_bounded(path: &Path) -> Result<Vec<u8>, ArtifactError> {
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

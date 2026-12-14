//! Path resolution and the sandbox checks: canonicalize, prove containment, and refuse an
//! alternate spelling on Windows.
//!
//! Extracted from `files.rs`. The parent re-exports `resolve_dir` (the sandbox check `runs.exec`
//! reuses) and glob-imports the rest, so the operations and tests keep the same paths.

use super::*;

/// Resolve `rel` (a directory relative to `root`) to the canonical directory it names.
///
/// This is the sandbox check `runs.exec` reuses for a command's working directory: the same
/// refusals a `list` gets (absolute, `..`, non-UTF-8, an escaping symlink, a non-directory) apply
/// before a process starts. It decides where the process begins, not what it can reach afterwards.
pub fn resolve_dir(root: &Path, rel: &Path) -> Result<PathBuf, FilesError> {
    validate(rel)?;
    let root = canonical_root(root)?;
    #[cfg(windows)]
    ensure_spelling(&root, rel)?;
    let directory = canonicalize(&root.join(rel))?;
    ensure_inside(&root, &directory)?;
    if !fs::metadata(&directory).map_err(FilesError::Io)?.is_dir() {
        return Err(FilesError::NotADirectory);
    }
    Ok(directory)
}

/// Resolve `rel` (a file relative to `root`) to the canonical file it names, with its metadata.
///
/// This is the containment check shared by [`read`] and [`read_preview`]: an absolute path, a `..`
/// component, a non-UTF-8 name, an escaping symlink, a missing file and a non-file are refused the
/// same way whichever reader asks. One resolver is what keeps the MCP read and the panel preview
/// from drifting apart. The metadata is returned so a caller can decide a cap from one stat.
pub(super) fn resolve_file(root: &Path, rel: &Path) -> Result<(PathBuf, fs::Metadata), FilesError> {
    validate(rel)?;
    let root = canonical_root(root)?;
    #[cfg(windows)]
    ensure_spelling(&root, rel)?;
    let path = canonicalize(&root.join(rel))?;
    ensure_inside(&root, &path)?;

    let metadata = fs::metadata(&path).map_err(FilesError::Io)?;
    if !metadata.is_file() {
        return Err(FilesError::NotAFile);
    }
    Ok((path, metadata))
}

/// The canonical parent of `rel`, checked to be inside `root` and to be a directory.
pub(super) fn resolve_parent(root: &Path, parent_rel: &Path) -> Result<PathBuf, FilesError> {
    let parent = match fs::canonicalize(root.join(parent_rel)) {
        Ok(parent) => parent,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(FilesError::MissingParent)
        }
        Err(error) => return Err(FilesError::Io(error)),
    };
    ensure_inside(root, &parent)?;
    if !fs::metadata(&parent).map_err(FilesError::Io)?.is_dir() {
        return Err(FilesError::NotADirectory);
    }
    Ok(parent)
}

/// Reject the shapes a relative path may not have, before the filesystem is consulted.
pub(super) fn validate(rel: &Path) -> Result<(), FilesError> {
    for component in rel.components() {
        match component {
            Component::ParentDir => return Err(FilesError::Parent),
            Component::RootDir | Component::Prefix(_) => return Err(FilesError::Absolute),
            Component::Normal(name) if name.to_str().is_none() => {
                return Err(FilesError::NonUtf8Name)
            }
            Component::Normal(_) | Component::CurDir => {}
        }
    }
    Ok(())
}

/// The root as the filesystem spells it: every later comparison is between canonical paths.
pub(super) fn canonical_root(root: &Path) -> Result<PathBuf, FilesError> {
    canonicalize(root)
}

/// Canonicalize one path, naming the two ordinary failures.
pub(super) fn canonicalize(path: &Path) -> Result<PathBuf, FilesError> {
    fs::canonicalize(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => FilesError::NotFound,
        _ => FilesError::Io(error),
    })
}

/// Whether `path` is the root or below it.
///
/// Both sides are canonical, so this is a component comparison rather than a string prefix: on
/// Windows it never mistakes `C:\root-other` for a child of `C:\root`, and it is not fooled by
/// case-insensitive spelling.
pub(super) fn inside(root: &Path, path: &Path) -> bool {
    path == root || path.starts_with(root)
}

pub(super) fn ensure_inside(root: &Path, path: &Path) -> Result<(), FilesError> {
    if inside(root, path) {
        Ok(())
    } else {
        Err(FilesError::OutsideRoot)
    }
}

/// Whether a Windows name could be an alternate spelling of a different stored name.
///
/// 8.3 short names carry `~` and a digit (`PROGRA~1`, `LONG-D~1`); the OS also strips trailing dots
/// and spaces. A normal component skips the directory scan entirely.
#[cfg(windows)]
pub(super) fn looks_like_alternate(name: &str) -> bool {
    name.ends_with('.')
        || name.ends_with(' ')
        || name
            .rsplit_once('~')
            .is_some_and(|(_, suffix)| suffix.as_bytes().first().is_some_and(u8::is_ascii_digit))
}

/// Check one component against the names the directory actually stores, case-insensitively.
#[cfg(windows)]
pub(super) fn ensure_entry_spelling(directory: &Path, requested: &str) -> Result<(), FilesError> {
    let folded = requested.to_lowercase();
    for entry in fs::read_dir(directory).map_err(FilesError::Io)? {
        let entry = entry.map_err(FilesError::Io)?;
        if entry.file_name().to_string_lossy().to_lowercase() == folded {
            return Ok(());
        }
    }
    Err(FilesError::AlternateSpelling)
}

/// Walk `rel` below `root`, checking the components that could be an alternate spelling.
///
/// This runs **before** the caller resolves anything: for each alternate-looking component the
/// parent directory's stored names are checked, so a trailing dot or an 8.3 alias is refused before
/// `canonicalize`, `metadata` or an open can let the OS choose a different name. `root` must already
/// be canonical (every caller gets it from [`canonical_root`]); each parent is canonicalized and
/// checked inside it before being listed, so the lookup never follows a prior component's symlink
/// out of the sandbox.
#[cfg(windows)]
pub(super) fn ensure_spelling(root: &Path, rel: &Path) -> Result<(), FilesError> {
    let mut directory = root.to_path_buf();
    for component in rel.components() {
        let Component::Normal(name) = component else {
            continue;
        };
        let name = name.to_str().ok_or(FilesError::NonUtf8Name)?;
        if looks_like_alternate(name) {
            let parent = canonicalize(&directory)?;
            ensure_inside(root, &parent)?;
            ensure_entry_spelling(&parent, name)?;
        }
        directory.push(name);
    }
    Ok(())
}

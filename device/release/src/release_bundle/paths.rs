//! Bundle path resolution and READY invalidation: `release_bundle/paths.rs`.
//!
//! Split from `release_bundle.rs`: the bodies are unchanged and the parent re-exports
//! `invalidate_ready` plus the helpers the stage and verify code reads.

use super::*;

pub(super) fn resolve_lenient(path: &Path) -> PathBuf {
    if let Ok(resolved) = std::fs::canonicalize(path) {
        return resolved;
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    // Canonicalize the longest existing ancestor, then re-apply the missing suffix.
    let mut existing = absolute.clone();
    let mut suffix: Vec<PathBuf> = Vec::new();
    while !existing.exists() {
        match existing.file_name() {
            Some(name) => {
                suffix.push(PathBuf::from(name));
                match existing.parent() {
                    Some(parent) => existing = parent.to_path_buf(),
                    None => break,
                }
            }
            None => break,
        }
    }
    let mut resolved = std::fs::canonicalize(&existing).unwrap_or(existing);
    for part in suffix.iter().rev() {
        if part.as_os_str() == ".." {
            resolved.pop();
        } else if part.as_os_str() != "." {
            resolved.push(part);
        }
    }
    resolved
}

pub(super) fn is_inside(inner: &Path, outer: &Path) -> bool {
    // Python: `outer in candidate.parents` (strict ancestors only).
    inner.ancestors().skip(1).any(|a| a == outer)
}

/// Python `invalidate_ready()`: on a failed verify, remove only this directory's own READY.
pub fn invalidate_ready(out: &Path) -> Result<()> {
    let ready = out.join(READY);
    if out.is_dir() && !is_symlink(out) && ready.is_file() && !is_symlink(&ready) {
        let expected = std::fs::canonicalize(out)?.join(READY);
        require(
            resolve_lenient(&ready) == expected,
            "READY resolved outside destination",
        )?;
        std::fs::remove_file(&ready)?;
    }
    Ok(())
}

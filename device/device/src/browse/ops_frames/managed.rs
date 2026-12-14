//! The pinned managed Chrome pack: where it lives and which version the installer laid down.
//!
//! Split from `ops_frames.rs` by cluster.

use std::path::{Path, PathBuf};

use super::{EmptyState, E6_NO_MANAGED_CHROME};

/// A pack is *managed* only when the pinned headless shell is under `<install>/browser/current`.
/// A system Chrome is never silently substituted for it (§10: system fallback is opt-in only).
#[allow(dead_code)]
pub fn require_managed_pack(install: Option<&Path>) -> Result<PathBuf, EmptyState> {
    let Some(install) = install else {
        return Err(E6_NO_MANAGED_CHROME);
    };
    let current = install.join("browser").join("current");
    ["chrome-headless-shell.exe", "chrome-headless-shell"]
        .into_iter()
        .map(|name| current.join(name))
        .find(|path| path.is_file())
        .ok_or(E6_NO_MANAGED_CHROME)
}

/// The version marker, when the installer laid one down. Absent means "untagged", which is not a
/// reason to hide a working pinned pack; a *present* mismatched marker is reported to the caller.
#[allow(dead_code)]
pub fn pack_version(install: &Path) -> Option<String> {
    std::fs::read_to_string(install.join("browser").join("current").join("version"))
        .ok()
        .map(|text| text.trim().to_owned())
}

//! The durable profile store: the document on disk, the store over it, the prefix lookup and
//! the owner-only file check.
//!
//! Split from `ssh_profiles.rs` (fourth cut). `super::*` brings the parent imports.

use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SshProfileDocument {
    version: u32,
    profiles: Vec<SshProfile>,
}

/// Validated, owner-only SSH profiles loaded from the device data directory.
#[derive(Clone, Debug, Default)]
pub struct SshProfileStore {
    profiles: BTreeMap<String, SshProfile>,
}

impl SshProfileStore {
    /// Load the whole store or fail closed; no partial registry is returned.
    pub fn load(path: &Path) -> Result<Self, SshProfileError> {
        let metadata = std::fs::metadata(path).map_err(|_| SshProfileError::invalid("store"))?;
        ensure_private_file(path, &metadata)?;
        let bytes = std::fs::read(path).map_err(|_| SshProfileError::invalid("store"))?;
        let document: SshProfileDocument =
            serde_json::from_slice(&bytes).map_err(|_| SshProfileError::invalid("store"))?;
        if document.version != 1 {
            return Err(SshProfileError::invalid("store.version"));
        }
        let mut profiles = BTreeMap::new();
        for profile in document.profiles {
            profile.check()?;
            if profiles.insert(profile.id.clone(), profile).is_some() {
                return Err(SshProfileError::invalid("store.profiles"));
            }
        }
        Ok(Self { profiles })
    }

    /// Authorize one plugin's actual argv against one profile grant.
    pub fn authorize(
        &self,
        profile_id: &str,
        plugin_id: &str,
        argv: &[String],
        requested_destructive: bool,
    ) -> Result<SshCommandClass, SshProfileError> {
        let profile = self
            .profiles
            .get(profile_id)
            .ok_or_else(|| SshProfileError::invalid("profile"))?;
        let grant = profile
            .grants
            .iter()
            .find(|grant| grant.plugin_id == plugin_id)
            .ok_or_else(|| SshProfileError::invalid("grant"))?;
        let executable = argv
            .first()
            .ok_or_else(|| SshProfileError::invalid("argv"))?;
        if !grant.allowed_executables.contains(executable) {
            return Err(SshProfileError::invalid("argv.executable"));
        }
        if longest_prefix(argv, &grant.destructive_prefixes).is_some() {
            if !requested_destructive {
                return Err(SshProfileError::invalid("consent"));
            }
            return Ok(SshCommandClass::Destructive);
        }
        if longest_prefix(argv, &grant.read_only_prefixes).is_some() {
            return Ok(SshCommandClass::ReadOnly);
        }
        Err(SshProfileError::invalid("argv.prefix"))
    }

    pub(crate) fn profile(&self, id: &str) -> Option<&SshProfile> {
        self.profiles.get(id)
    }
}

fn longest_prefix<'a>(argv: &[String], prefixes: &'a [Vec<String>]) -> Option<&'a [String]> {
    prefixes
        .iter()
        .filter(|prefix| argv.starts_with(prefix))
        .max_by_key(|prefix| prefix.len())
        .map(Vec::as_slice)
}

#[cfg(unix)]
fn ensure_private_file(path: &Path, metadata: &std::fs::Metadata) -> Result<(), SshProfileError> {
    use std::os::unix::fs::PermissionsExt;

    let _ = path;
    if metadata.permissions().mode() & 0o077 == 0 {
        Ok(())
    } else {
        Err(SshProfileError::invalid("store.permissions"))
    }
}

#[cfg(windows)]
fn ensure_private_file(path: &Path, _metadata: &std::fs::Metadata) -> Result<(), SshProfileError> {
    summrise_winsec::verify(path).map_err(|_| SshProfileError::invalid("store.permissions"))?;
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn ensure_private_file(_path: &Path, _metadata: &std::fs::Metadata) -> Result<(), SshProfileError> {
    Err(SshProfileError::invalid("store.permissions"))
}

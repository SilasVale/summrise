//! The commands one plugin may execute through a profile: the grant and the prefix checks it
//! makes of itself.
//!
//! Split from `ssh_profiles.rs` (second cut). `super::*` brings the parent imports.

use super::*;

/// The commands one plugin may execute through this profile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SshGrant {
    pub plugin_id: String,
    pub allowed_executables: Vec<String>,
    pub read_only_prefixes: Vec<Vec<String>>,
    pub destructive_prefixes: Vec<Vec<String>>,
}

impl SshGrant {
    pub(crate) fn check(&self) -> Result<(), SshProfileError> {
        if !valid_id(&self.plugin_id) {
            return Err(SshProfileError::invalid("grants.plugin_id"));
        }
        if self.allowed_executables.is_empty() {
            return Err(SshProfileError::invalid("grants.allowed_executables"));
        }
        let mut executables = BTreeSet::new();
        for executable in &self.allowed_executables {
            if !valid_remote_arg(executable) || !executable.starts_with('/') {
                return Err(SshProfileError::invalid("grants.allowed_executables"));
            }
            if !executables.insert(executable) {
                return Err(SshProfileError::invalid("grants.allowed_executables"));
            }
        }

        let mut read_only = BTreeSet::new();
        for prefix in &self.read_only_prefixes {
            check_prefix(prefix, &executables)?;
            if !read_only.insert(prefix) {
                return Err(SshProfileError::invalid("grants.read_only_prefixes"));
            }
        }
        let mut destructive = BTreeSet::new();
        for prefix in &self.destructive_prefixes {
            check_prefix(prefix, &executables)?;
            if !destructive.insert(prefix) {
                return Err(SshProfileError::invalid("grants.destructive_prefixes"));
            }
        }
        if read_only.iter().any(|read| {
            destructive
                .iter()
                .any(|destructive| prefixes_overlap(read, destructive))
        }) {
            return Err(SshProfileError::invalid("grants.prefixes"));
        }
        Ok(())
    }
}

//! One operator-provisioned SSH connection: what a profile is and the checks a profile makes
//! of itself.
//!
//! Split from `ssh_profiles.rs` (first cut). `super::*` brings the parent imports.

use super::*;

/// One operator-provisioned SSH connection and its plugin grants.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SshProfile {
    pub id: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub key_path: PathBuf,
    /// Explicit `SHA256:<base64>` fingerprint; trust-on-first-use is not supported.
    pub host_key: String,
    /// Literal secret values to remove from command output; never regexes.
    #[serde(default)]
    pub redact_patterns: Vec<String>,
    pub grants: Vec<SshGrant>,
}

impl SshProfile {
    /// Validate the closed profile shape without touching the filesystem.
    pub fn check(&self) -> Result<(), SshProfileError> {
        if !valid_id(&self.id) {
            return Err(SshProfileError::invalid("id"));
        }
        if self.host.is_empty()
            || self.host.len() > 255
            || self.host.chars().any(char::is_whitespace)
            || self.host.chars().any(char::is_control)
        {
            return Err(SshProfileError::invalid("host"));
        }
        if self.port == 0 {
            return Err(SshProfileError::invalid("port"));
        }
        if self.user.is_empty()
            || self.user.len() > 64
            || self.user.chars().any(char::is_whitespace)
            || self.user.chars().any(char::is_control)
        {
            return Err(SshProfileError::invalid("user"));
        }
        if !self.key_path.is_absolute() {
            return Err(SshProfileError::invalid("key_path"));
        }
        if !valid_host_key(&self.host_key) {
            return Err(SshProfileError::invalid("host_key"));
        }
        let mut redact_patterns = BTreeSet::new();
        if self.redact_patterns.len() > 64
            || self.redact_patterns.iter().any(|pattern| {
                pattern.is_empty()
                    || pattern.len() > 256
                    || pattern == "[REDACTED]"
                    || pattern.chars().any(char::is_control)
                    || !redact_patterns.insert(pattern)
            })
        {
            return Err(SshProfileError::invalid("redact_patterns"));
        }
        if self.grants.is_empty() {
            return Err(SshProfileError::invalid("grants"));
        }
        let mut plugin_ids = BTreeSet::new();
        for grant in &self.grants {
            grant.check()?;
            if !plugin_ids.insert(&grant.plugin_id) {
                return Err(SshProfileError::invalid("grants"));
            }
        }
        Ok(())
    }
}

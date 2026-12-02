use base64::engine::general_purpose::STANDARD_NO_PAD;
use base64::Engine as _;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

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
    fn check(&self) -> Result<(), SshProfileError> {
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

fn check_prefix(prefix: &[String], executables: &BTreeSet<&String>) -> Result<(), SshProfileError> {
    let Some(executable) = prefix.first() else {
        return Err(SshProfileError::invalid("grants.prefixes"));
    };
    if !executables.contains(executable) || prefix.iter().any(|arg| !valid_remote_arg(arg)) {
        return Err(SshProfileError::invalid("grants.prefixes"));
    }
    Ok(())
}

fn prefixes_overlap(left: &[String], right: &[String]) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

fn valid_id(value: &str) -> bool {
    (3..=64).contains(&value.len())
        && value
            .as_bytes()
            .first()
            .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        })
}

fn valid_remote_arg(value: &str) -> bool {
    !value.is_empty() && value.len() <= 4096 && !value.chars().any(char::is_control)
}

fn valid_host_key(value: &str) -> bool {
    let Some(fingerprint) = value.strip_prefix("SHA256:") else {
        return false;
    };
    if fingerprint.len() != 43 || fingerprint.ends_with('=') {
        return false;
    }
    let Ok(decoded) = STANDARD_NO_PAD.decode(fingerprint) else {
        return false;
    };
    decoded.len() == 32 && STANDARD_NO_PAD.encode(decoded) == fingerprint
}

/// The command class the host decided from the actual argv, not the plugin's claim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SshCommandClass {
    ReadOnly,
    Destructive,
}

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

/// A safe profile/contract error. It names a field, never its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SshProfileError {
    pub field: &'static str,
}

impl SshProfileError {
    fn invalid(field: &'static str) -> Self {
        Self { field }
    }
}

impl fmt::Display for SshProfileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "the SSH profile {} is invalid", self.field)
    }
}

impl std::error::Error for SshProfileError {}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::{json, Value};

    use super::{SshCommandClass, SshProfile, SshProfileStore};
    use crate::test_support::TempDir;

    fn key_path() -> &'static str {
        if cfg!(windows) {
            r"C:\ProgramData\SummriseBridge\dsh-workspace"
        } else {
            "/home/operator/.ssh/work-build"
        }
    }

    fn profile() -> Value {
        json!({
            "id": "work-build",
            "host": "10.10.61.83",
            "port": 22122,
            "user": "zhengsaisi",
            "key_path": key_path(),
            "host_key": "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            "grants": [{
                "plugin_id": "com.summrise.kiln",
                "allowed_executables": ["/home/zhengsaisi/.local/bin/kiln"],
                "read_only_prefixes": [["/home/zhengsaisi/.local/bin/kiln", "--json", "projects", "list"]],
                "destructive_prefixes": [["/home/zhengsaisi/.local/bin/kiln", "--json", "build", "start"]]
            }]
        })
    }

    fn parsed(value: Value) -> SshProfile {
        serde_json::from_value(value).expect("the profile has the closed shape")
    }

    #[test]
    fn a_complete_profile_with_explicit_host_key_checks() {
        parsed(profile()).check().expect("the profile is valid");
    }

    #[test]
    fn host_key_is_required_and_must_be_a_sha256_fingerprint() {
        let mut value = profile();
        value.as_object_mut().unwrap().remove("host_key");
        assert!(serde_json::from_value::<SshProfile>(value).is_err());

        for invalid in [
            "trust-on-first-use",
            "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            "SHA256:BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
            "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        ] {
            let mut value = profile();
            value["host_key"] = json!(invalid);
            assert!(parsed(value).check().is_err(), "{invalid}");
        }
    }

    #[test]
    fn key_path_must_be_absolute() {
        let mut value = profile();
        value["key_path"] = json!("relative/key");
        assert!(parsed(value).check().is_err());
    }

    #[test]
    fn identity_and_network_fields_are_bounded_and_nonempty() {
        for (field, bad) in [
            ("id", json!("")),
            ("host", json!("")),
            ("port", json!(0)),
            ("user", json!("")),
        ] {
            let mut value = profile();
            value[field] = bad;
            assert!(parsed(value).check().is_err(), "{field}");
        }
    }

    #[test]
    fn grants_require_plugin_executables_and_prefixes() {
        let mut value = profile();
        value["grants"] = json!([]);
        assert!(parsed(value).check().is_err());

        let mut value = profile();
        value["grants"][0]["allowed_executables"] = json!([]);
        assert!(parsed(value).check().is_err());

        let mut value = profile();
        value["grants"][0]["read_only_prefixes"] = json!([[]]);
        assert!(parsed(value).check().is_err());
    }

    #[test]
    fn every_prefix_starts_at_an_allowed_executable() {
        let mut value = profile();
        value["grants"][0]["read_only_prefixes"] = json!([["/usr/bin/other", "--json"]]);
        assert!(parsed(value).check().is_err());
    }

    #[test]
    fn the_same_prefix_cannot_be_both_read_only_and_destructive() {
        let mut value = profile();
        value["grants"][0]["destructive_prefixes"] =
            value["grants"][0]["read_only_prefixes"].clone();
        assert!(parsed(value).check().is_err());
    }

    #[test]
    fn read_and_destructive_prefixes_must_not_overlap_by_prefix() {
        let mut value = profile();
        value["grants"][0]["destructive_prefixes"] =
            json!([["/home/zhengsaisi/.local/bin/kiln", "--json"]]);
        assert!(parsed(value).check().is_err());
    }

    #[test]
    fn configured_redaction_patterns_are_bounded_literals() {
        let mut value = profile();
        value["redact_patterns"] = json!(["custom-secret"]);
        parsed(value).check().expect("literal patterns are valid");

        for invalid in [json!(""), json!("line\nbreak")] {
            let mut value = profile();
            value["redact_patterns"] = json!([invalid]);
            assert!(parsed(value).check().is_err());
        }

        let mut value = profile();
        value["redact_patterns"] = json!(vec!["x"; 65]);
        assert!(parsed(value).check().is_err());

        let mut value = profile();
        value["redact_patterns"] = json!(["same", "same"]);
        assert!(parsed(value).check().is_err());

        let mut value = profile();
        value["redact_patterns"] = json!(["[REDACTED]"]);
        assert!(parsed(value).check().is_err());
    }

    #[test]
    fn errors_do_not_echo_key_paths_or_host_secrets() {
        let mut value = profile();
        value["key_path"] = json!("relative/super-secret-key");
        let error = parsed(value).check().expect_err("relative key path");
        let text = error.to_string();
        assert!(!text.contains("super-secret-key"), "{text}");
        assert!(!text.contains("10.10.61.83"), "{text}");
    }

    fn store_document() -> Value {
        json!({"version": 1, "profiles": [profile()]})
    }

    fn write_store(temp: &TempDir, document: Value) -> std::path::PathBuf {
        let path = temp.join("ssh-profiles.json");
        fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        #[cfg(windows)]
        summrise_winsec::protect_file(&path).expect("the store can be protected");
        path
    }

    #[cfg(unix)]
    #[test]
    fn store_requires_owner_only_file_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let temp = TempDir::new("ssh-profile-permissions");
        let path = write_store(&temp, store_document());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(SshProfileStore::load(&path).is_err());

        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(SshProfileStore::load(&path).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn store_requires_protected_windows_dacl() {
        let temp = TempDir::new("ssh-profile-permissions");
        let path = temp.join("ssh-profiles.json");
        fs::write(&path, serde_json::to_vec(&store_document()).unwrap()).unwrap();
        assert!(SshProfileStore::load(&path).is_err());

        summrise_winsec::protect_file(&path).expect("the profile can be protected");
        assert!(SshProfileStore::load(&path).is_ok());
    }

    #[test]
    fn unknown_version_duplicate_profiles_and_torn_json_are_refused() {
        let temp = TempDir::new("ssh-profile-store-shape");
        let mut document = store_document();
        document["version"] = json!(2);
        assert!(SshProfileStore::load(&write_store(&temp, document)).is_err());

        let mut document = store_document();
        document["profiles"] = json!([profile(), profile()]);
        assert!(SshProfileStore::load(&write_store(&temp, document)).is_err());

        let path = write_store(&temp, store_document());
        fs::write(&path, b"{\"version\":1,\"profiles\":[").unwrap();
        assert!(SshProfileStore::load(&path).is_err());
    }

    #[test]
    fn a_plugin_without_a_profile_grant_is_refused() {
        let temp = TempDir::new("ssh-profile-grant");
        let path = write_store(&temp, store_document());
        let store = SshProfileStore::load(&path).unwrap();
        let argv = vec!["/home/zhengsaisi/.local/bin/kiln".to_owned()];
        assert!(store
            .authorize("work-build", "com.example.other", &argv, false)
            .is_err());
    }

    #[test]
    fn read_and_destructive_prefixes_are_classified() {
        let temp = TempDir::new("ssh-profile-policy");
        let path = write_store(&temp, store_document());
        let store = SshProfileStore::load(&path).unwrap();

        let read = vec![
            "/home/zhengsaisi/.local/bin/kiln".to_owned(),
            "--json".to_owned(),
            "projects".to_owned(),
            "list".to_owned(),
        ];
        assert_eq!(
            store
                .authorize("work-build", "com.summrise.kiln", &read, false)
                .unwrap(),
            SshCommandClass::ReadOnly
        );

        let destructive = vec![
            "/home/zhengsaisi/.local/bin/kiln".to_owned(),
            "--json".to_owned(),
            "build".to_owned(),
            "start".to_owned(),
        ];
        assert_eq!(
            store
                .authorize("work-build", "com.summrise.kiln", &destructive, true)
                .unwrap(),
            SshCommandClass::Destructive
        );
    }

    #[test]
    fn destructive_argv_cannot_be_downgraded_by_the_caller() {
        let temp = TempDir::new("ssh-profile-consent");
        let path = write_store(&temp, store_document());
        let store = SshProfileStore::load(&path).unwrap();
        let argv = vec![
            "/home/zhengsaisi/.local/bin/kiln".to_owned(),
            "--json".to_owned(),
            "build".to_owned(),
            "start".to_owned(),
        ];
        assert!(store
            .authorize("work-build", "com.summrise.kiln", &argv, false)
            .is_err());
    }

    #[test]
    fn an_allowed_executable_with_an_unknown_prefix_is_refused() {
        let temp = TempDir::new("ssh-profile-prefix-refusal");
        let path = write_store(&temp, store_document());
        let store = SshProfileStore::load(&path).unwrap();
        let argv = vec![
            "/home/zhengsaisi/.local/bin/kiln".to_owned(),
            "--json".to_owned(),
            "not-granted".to_owned(),
        ];
        assert!(store
            .authorize("work-build", "com.summrise.kiln", &argv, false)
            .is_err());
    }

    #[test]
    fn unknown_executable_or_profile_is_refused_without_echoing_argv() {
        let temp = TempDir::new("ssh-profile-refusal");
        let path = write_store(&temp, store_document());
        let store = SshProfileStore::load(&path).unwrap();
        let argv = vec!["/usr/bin/super-secret-command".to_owned()];
        let error = store
            .authorize("work-build", "com.summrise.kiln", &argv, false)
            .expect_err("the executable is not granted");
        assert!(!error.to_string().contains("super-secret-command"));
        assert!(store
            .authorize("missing", "com.summrise.kiln", &argv, false)
            .is_err());
    }
}

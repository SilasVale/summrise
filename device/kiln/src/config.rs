use std::collections::BTreeMap;
use std::fmt;
use std::path::Component;

use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

const MAX_PROJECTS: usize = 256;
const MAX_PACKAGES: usize = 64;
const MAX_GLOBS: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigError {
    field: &'static str,
    reason: &'static str,
}

impl ConfigError {
    fn new(field: &'static str, reason: &'static str) -> Self {
        Self { field, reason }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.field, self.reason)
    }
}

impl std::error::Error for ConfigError {}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(try_from = "DeviceConfigRaw", deny_unknown_fields)]
pub struct DeviceConfig {
    pub profile: String,
    pub projects: BTreeMap<String, DeviceProjectPolicy>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceProjectPolicy {
    pub packages: Vec<String>,
    pub allow_full_build: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeviceConfigRaw {
    profile: String,
    #[serde(deserialize_with = "unique_projects")]
    projects: BTreeMap<String, DeviceProjectPolicy>,
}

impl DeviceConfig {
    pub fn from_value(value: serde_json::Value) -> Result<Self, ConfigError> {
        serde_json::from_value(value)
            .map_err(|_| ConfigError::new("config", "invalid JSON or field shape"))
    }

    pub fn from_json(text: &str) -> Result<Self, ConfigError> {
        serde_json::from_str(text)
            .map_err(|_| ConfigError::new("config", "invalid JSON or field shape"))
    }
}

impl TryFrom<DeviceConfigRaw> for DeviceConfig {
    type Error = ConfigError;

    fn try_from(raw: DeviceConfigRaw) -> Result<Self, Self::Error> {
        if !valid_id(&raw.profile) {
            return Err(ConfigError::new(
                "profile",
                "must be a bounded lowercase id",
            ));
        }
        if raw.projects.is_empty() || raw.projects.len() > MAX_PROJECTS {
            return Err(ConfigError::new(
                "projects",
                "must contain 1..=256 projects",
            ));
        }
        for (id, policy) in &raw.projects {
            if !valid_id(id) {
                return Err(ConfigError::new(
                    "projects",
                    "contains an invalid project id",
                ));
            }
            policy.validate()?;
        }
        Ok(Self {
            profile: raw.profile,
            projects: raw.projects,
        })
    }
}

impl DeviceProjectPolicy {
    fn validate(&self) -> Result<(), ConfigError> {
        if self.packages.len() > MAX_PACKAGES {
            return Err(ConfigError::new("packages", "too many packages"));
        }
        let mut seen = BTreeMap::new();
        for package in &self.packages {
            if !valid_package(package) || seen.insert(package, ()).is_some() {
                return Err(ConfigError::new(
                    "packages",
                    "must be unique bounded package names",
                ));
            }
        }
        if self.packages.is_empty() && !self.allow_full_build {
            return Err(ConfigError::new(
                "projects",
                "must allow a full build or at least one package",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(try_from = "WorkConfigRaw", deny_unknown_fields)]
pub struct WorkConfig {
    pub version: u32,
    pub projects: BTreeMap<String, ProjectConfig>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(try_from = "ProjectConfigRaw", deny_unknown_fields)]
pub struct ProjectConfig {
    pub root: String,
    pub preflight_script: String,
    pub build_script: String,
    pub package_mode: bool,
    pub allowed_packages: Vec<String>,
    pub artifact_globs: Vec<String>,
    pub env_file: Option<String>,
    pub allow_empty_artifacts: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkConfigRaw {
    version: u32,
    #[serde(deserialize_with = "unique_projects")]
    projects: BTreeMap<String, ProjectConfig>,
}

impl WorkConfig {
    pub fn from_value(value: serde_json::Value) -> Result<Self, ConfigError> {
        serde_json::from_value(value)
            .map_err(|_| ConfigError::new("config", "invalid JSON or field shape"))
    }

    pub fn from_json(text: &str) -> Result<Self, ConfigError> {
        serde_json::from_str(text)
            .map_err(|_| ConfigError::new("config", "invalid JSON or field shape"))
    }
}

impl TryFrom<WorkConfigRaw> for WorkConfig {
    type Error = ConfigError;

    fn try_from(raw: WorkConfigRaw) -> Result<Self, Self::Error> {
        if raw.version != 1 {
            return Err(ConfigError::new("version", "only version 1 is supported"));
        }
        if raw.projects.is_empty() || raw.projects.len() > MAX_PROJECTS {
            return Err(ConfigError::new(
                "projects",
                "must contain 1..=256 projects",
            ));
        }
        for id in raw.projects.keys() {
            if !valid_id(id) {
                return Err(ConfigError::new(
                    "projects",
                    "contains an invalid project id",
                ));
            }
        }
        Ok(Self {
            version: raw.version,
            projects: raw.projects,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectConfigRaw {
    root: String,
    preflight_script: String,
    build_script: String,
    package_mode: bool,
    allowed_packages: Vec<String>,
    artifact_globs: Vec<String>,
    #[serde(default)]
    env_file: Option<String>,
    allow_empty_artifacts: bool,
}

impl TryFrom<ProjectConfigRaw> for ProjectConfig {
    type Error = ConfigError;

    fn try_from(raw: ProjectConfigRaw) -> Result<Self, Self::Error> {
        if !valid_root(&raw.root) {
            return Err(ConfigError::new("root", "must be a bounded contained path"));
        }
        for (field, path) in [
            ("preflight_script", &raw.preflight_script),
            ("build_script", &raw.build_script),
        ] {
            if !valid_relative(path) {
                return Err(ConfigError::new(
                    field,
                    "must be relative and contain no '..'",
                ));
            }
        }
        if let Some(path) = &raw.env_file {
            if !valid_relative(path) {
                return Err(ConfigError::new(
                    "env_file",
                    "must be relative and contain no '..'",
                ));
            }
        }
        if raw.allowed_packages.len() > MAX_PACKAGES {
            return Err(ConfigError::new("allowed_packages", "too many packages"));
        }
        let mut packages = BTreeMap::new();
        for package in &raw.allowed_packages {
            if !valid_package(package) || packages.insert(package, ()).is_some() {
                return Err(ConfigError::new(
                    "allowed_packages",
                    "must be unique bounded package names",
                ));
            }
        }
        if raw.package_mode != !raw.allowed_packages.is_empty() {
            return Err(ConfigError::new(
                "allowed_packages",
                "must agree with package_mode",
            ));
        }
        if raw.artifact_globs.len() > MAX_GLOBS {
            return Err(ConfigError::new("artifact_globs", "too many globs"));
        }
        for glob in &raw.artifact_globs {
            if !valid_relative(glob) {
                return Err(ConfigError::new(
                    "artifact_globs",
                    "must be relative and contain no '..'",
                ));
            }
        }
        if raw.artifact_globs.is_empty() && !raw.allow_empty_artifacts {
            return Err(ConfigError::new(
                "artifact_globs",
                "must be nonempty unless empty artifacts are allowed",
            ));
        }
        Ok(Self {
            root: raw.root,
            preflight_script: raw.preflight_script,
            build_script: raw.build_script,
            package_mode: raw.package_mode,
            allowed_packages: raw.allowed_packages,
            artifact_globs: raw.artifact_globs,
            env_file: raw.env_file,
            allow_empty_artifacts: raw.allow_empty_artifacts,
        })
    }
}

fn unique_projects<'de, K, V, D>(deserializer: D) -> Result<BTreeMap<K, V>, D::Error>
where
    K: Deserialize<'de> + Ord,
    V: Deserialize<'de>,
    D: Deserializer<'de>,
{
    struct Projects<K, V> {
        _marker: std::marker::PhantomData<(K, V)>,
    }

    impl<'de, K, V> Visitor<'de> for Projects<K, V>
    where
        K: Deserialize<'de> + Ord,
        V: Deserialize<'de>,
    {
        type Value = BTreeMap<K, V>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a map with unique project ids")
        }

        fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
        where
            A: MapAccess<'de>,
        {
            let mut entries = BTreeMap::new();
            while let Some(key) = map.next_key::<K>()? {
                if entries.contains_key(&key) {
                    return Err(de::Error::duplicate_field("projects"));
                }
                entries.insert(key, map.next_value::<V>()?);
            }
            Ok(entries)
        }
    }

    deserializer.deserialize_map(Projects {
        _marker: std::marker::PhantomData,
    })
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        })
}

fn valid_package(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

fn valid_root(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 4096
        && !value.chars().any(char::is_control)
        && !has_parent(value)
}

fn valid_relative(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 512
        && !value.chars().any(char::is_control)
        && !has_windows_prefix(value)
        && !has_parent(value)
        && std::path::Path::new(value)
            .components()
            .all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
}

fn has_parent(value: &str) -> bool {
    value.split(['/', '\\']).any(|component| component == "..")
}

fn has_windows_prefix(value: &str) -> bool {
    let bytes = value.as_bytes();
    value.starts_with('\\') || value.starts_with('/') || bytes.get(1) == Some(&b':')
}

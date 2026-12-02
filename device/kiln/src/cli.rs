use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::config::WorkConfig;
use crate::envelope::KIND_ERROR;

const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

/// A typed CLI failure.
///
/// The code is a stable, closed identifier. The message is safe to show to a
/// user: it never contains host paths, script output, environment values, or
/// other untrusted text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliError {
    code: &'static str,
    message: String,
}

impl CliError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn code(&self) -> &'static str {
        self.code
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for CliError {}

pub type CliResult<T> = Result<T, CliError>;

/// A safe summary of one configured project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProjectSummary {
    pub id: String,
    pub root_present: bool,
    pub package_mode: bool,
}

/// Lists configured projects without echoing their roots.
pub fn run_projects(config: &WorkConfig) -> CliResult<Vec<ProjectSummary>> {
    Ok(config
        .projects
        .iter()
        .map(|(id, project)| ProjectSummary {
            id: id.clone(),
            root_present: is_directory(project.root.as_str()),
            package_mode: project.package_mode,
        })
        .collect())
}

fn is_directory(path: &str) -> bool {
    fs::metadata(path)
        .map(|metadata| metadata.is_dir())
        .unwrap_or(false)
}

/// The path of the owner-only work configuration.
pub fn config_path() -> CliResult<PathBuf> {
    if let Some(path) = std::env::var_os("KILN_CONFIG") {
        return Ok(PathBuf::from(path));
    }
    if let Some(base) = std::env::var_os("XDG_CONFIG_HOME") {
        return Ok(PathBuf::from(base).join("kiln").join("projects.json"));
    }
    let home = std::env::var_os("HOME")
        .ok_or_else(|| CliError::new("config_unavailable", "work config is unavailable"))?;
    Ok(PathBuf::from(home)
        .join(".config")
        .join("kiln")
        .join("projects.json"))
}

/// Loads and validates the owner-only work configuration.
pub fn load_work_config() -> CliResult<WorkConfig> {
    let path = config_path()?;
    let metadata = fs::metadata(&path)
        .map_err(|_| CliError::new("config_unavailable", "work config is unavailable"))?;
    if !metadata.is_file() || metadata.len() > MAX_CONFIG_BYTES {
        return Err(CliError::new(
            "config_unavailable",
            "work config is unavailable",
        ));
    }
    if !owner_only(&metadata) {
        return Err(CliError::new(
            "insecure_permissions",
            "work config permissions are too open",
        ));
    }
    let text = fs::read_to_string(&path)
        .map_err(|_| CliError::new("config_unavailable", "work config is unavailable"))?;
    WorkConfig::from_json(&text)
        .map_err(|_| CliError::new("config_invalid", "work config is invalid"))
}

/// Whether group and other have no access, as owner-only files must be.
#[cfg(unix)]
pub(crate) fn owner_only(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;

    metadata.permissions().mode() & 0o077 == 0
}

#[cfg(not(unix))]
pub(crate) fn owner_only(_metadata: &fs::Metadata) -> bool {
    true
}

/// A path joined onto a root and then checked to remain inside that root.
pub(crate) fn contained_file(root: &Path, relative: &str) -> CliResult<PathBuf> {
    let candidate = root.join(relative);
    let canonical = fs::canonicalize(&candidate)
        .map_err(|_| CliError::new("path_unavailable", "configured path is unavailable"))?;
    if !canonical.starts_with(root) {
        return Err(CliError::new(
            "path_escape",
            "configured path escapes the project root",
        ));
    }
    let metadata = fs::metadata(&canonical)
        .map_err(|_| CliError::new("path_unavailable", "configured path is unavailable"))?;
    if !metadata.is_file() {
        return Err(CliError::new(
            "path_unavailable",
            "configured path is unavailable",
        ));
    }
    Ok(canonical)
}

/// A JSON envelope written by the `kiln` command line: one object per call.
#[derive(Clone, Debug, Serialize)]
pub struct Response<T> {
    pub ok: bool,
    pub kind: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<&'static str>,
}

impl<T> Response<T> {
    pub fn ok(kind: &'static str, message: impl Into<String>, data: T) -> Self {
        Self {
            ok: true,
            kind,
            message: message.into(),
            data: Some(data),
            code: None,
        }
    }

    /// A typed failure that still carries its validated result.
    pub fn failure(
        kind: &'static str,
        message: impl Into<String>,
        code: &'static str,
        data: T,
    ) -> Self {
        Self {
            ok: false,
            kind,
            message: message.into(),
            data: Some(data),
            code: Some(code),
        }
    }
}

impl Response<()> {
    pub fn error(error: &CliError) -> Self {
        Self {
            ok: false,
            kind: KIND_ERROR,
            message: error.to_string(),
            data: None,
            code: Some(error.code()),
        }
    }
}

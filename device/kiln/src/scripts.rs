use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::cli::{contained_file, owner_only, CliError, CliResult};
use crate::config::{ProjectConfig, WorkConfig};

const MAX_STDOUT_BYTES: u64 = 256 * 1024;
const MAX_STDERR_BYTES: u64 = 64 * 1024;
const MAX_ENV_BYTES: u64 = 64 * 1024;
const MAX_ENV_KEYS: usize = 64;
const MAX_ENV_KEY_LEN: usize = 64;
const MAX_ENV_VALUE_LEN: usize = 8192;
const MAX_CHECKS: usize = 256;
const MAX_CHECK_ID_LEN: usize = 64;
const MAX_MESSAGE_LEN: usize = 1024;
const MAX_NEXT_ACTION_LEN: usize = 512;
const MAX_SUMMARY_LEN: usize = 1024;
const MAX_REPORTED_CHECKS: usize = 8;

/// One check reported by the project's approved preflight script.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub id: String,
    pub status: CheckStatus,
    pub message: String,
    #[serde(deserialize_with = "required_option")]
    pub next_action: Option<String>,
}

/// `next_action` is required in the report but may be `null`.
fn required_option<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckStatus {
    Pass,
    Fail,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Drift {
    pub status: DriftStatus,
    pub summary: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DriftStatus {
    Clean,
    Dirty,
    Unknown,
}

/// The closed preflight result contract.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreflightReport {
    pub ok: bool,
    pub checks: Vec<Check>,
    pub drift: Drift,
}

/// A preflight report plus the classified failure it implies, when it failed.
///
/// Unlike [`run_preflight`], this keeps a schema-valid report even when the
/// script's exit code classifies the run as failed or unknown, so callers can
/// return typed checks, drift, and `next_action` to the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreflightOutcome {
    pub report: PreflightReport,
    pub failure: Option<CliError>,
}

/// Runs the approved preflight script for one configured project.
///
/// The script is invoked with a fixed argv, a minimal environment, and the
/// canonical project root as its working directory. A report is returned only
/// when the script exits 0 with a consistent `ok: true` result; every other
/// outcome is a typed, safe error.
pub fn run_preflight(config: &WorkConfig, project_id: &str) -> CliResult<PreflightReport> {
    let outcome = inspect_preflight(config, project_id)?;
    match outcome.failure {
        Some(failure) => Err(failure),
        None => Ok(outcome.report),
    }
}

/// Runs the approved preflight script and always keeps a validated report.
///
/// This validates exactly like [`run_preflight`] but, for a classified failure,
/// returns the report together with the typed error instead of discarding it.
pub fn inspect_preflight(config: &WorkConfig, project_id: &str) -> CliResult<PreflightOutcome> {
    let project = config
        .projects
        .get(project_id)
        .ok_or_else(|| CliError::new("unknown_project", "unknown project"))?;
    let root = canonical_root(project.root.as_str())?;
    let script = contained_file(&root, &project.preflight_script)?;
    require_executable(&script)?;
    let environment = build_environment(&root, project)?;
    let output = run_script(&script, &root, project_id, &environment)?;
    let report = parse_report(&output.stdout)?;
    validate_report(&report)?;
    let failure = classify(&report, output.code).err();
    Ok(PreflightOutcome { report, failure })
}

pub(crate) fn canonical_root(root: &str) -> CliResult<std::path::PathBuf> {
    let canonical = fs::canonicalize(root)
        .map_err(|_| CliError::new("root_unavailable", "project root is unavailable"))?;
    let metadata = fs::metadata(&canonical)
        .map_err(|_| CliError::new("root_unavailable", "project root is unavailable"))?;
    if !metadata.is_dir() {
        return Err(CliError::new(
            "root_unavailable",
            "project root is unavailable",
        ));
    }
    Ok(canonical)
}

#[cfg(unix)]
pub(crate) fn require_executable(path: &Path) -> CliResult<()> {
    use std::os::unix::fs::PermissionsExt;

    let metadata = fs::metadata(path)
        .map_err(|_| CliError::new("script_unavailable", "preflight script is unavailable"))?;
    if metadata.permissions().mode() & 0o111 == 0 {
        return Err(CliError::new(
            "script_unavailable",
            "preflight script is not executable",
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn require_executable(_path: &Path) -> CliResult<()> {
    Ok(())
}

pub(crate) fn fixed_environment() -> Vec<(OsString, OsString)> {
    let path =
        std::env::var_os("PATH").unwrap_or_else(|| OsString::from("/usr/local/bin:/usr/bin:/bin"));
    let home = std::env::var_os("HOME").unwrap_or_else(|| OsString::from("/"));
    vec![
        (OsString::from("PATH"), path),
        (OsString::from("HOME"), home),
        (OsString::from("LANG"), OsString::from("C.UTF-8")),
        (OsString::from("TERM"), OsString::from("dumb")),
    ]
}

/// Parses only the `env.json` entries, with the same validation used to build
/// a script environment. This is the single source of both the script env and
/// the CLI-boundary redaction inputs.
fn configured_environment(
    root: &Path,
    project: &ProjectConfig,
) -> CliResult<Vec<(OsString, OsString)>> {
    let mut environment = Vec::new();
    let Some(relative) = project.env_file.as_deref() else {
        return Ok(environment);
    };
    let path = contained_file(root, relative)?;
    let metadata = fs::metadata(&path)
        .map_err(|_| CliError::new("env_unavailable", "env file is unavailable"))?;
    if !owner_only(&metadata) {
        return Err(CliError::new(
            "insecure_permissions",
            "env file permissions are too open",
        ));
    }
    if metadata.len() > MAX_ENV_BYTES {
        return Err(CliError::new("env_invalid", "env file is invalid"));
    }
    let text = fs::read_to_string(&path)
        .map_err(|_| CliError::new("env_invalid", "env file is invalid"))?;
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|_| CliError::new("env_invalid", "env file is invalid"))?;
    let object = value
        .as_object()
        .ok_or_else(|| CliError::new("env_invalid", "env file is invalid"))?;
    if object.len() > MAX_ENV_KEYS {
        return Err(CliError::new("env_invalid", "env file is invalid"));
    }
    for (key, value) in object {
        valid_env_key(key).map_err(|_| CliError::new("env_invalid", "env file is invalid"))?;
        let value = value
            .as_str()
            .ok_or_else(|| CliError::new("env_invalid", "env file is invalid"))?;
        if value.len() > MAX_ENV_VALUE_LEN || value.contains('\0') {
            return Err(CliError::new("env_invalid", "env file is invalid"));
        }
        environment.push((OsString::from(key), OsString::from(value)));
    }
    Ok(environment)
}

pub(crate) fn build_environment(
    root: &Path,
    project: &ProjectConfig,
) -> CliResult<Vec<(OsString, OsString)>> {
    let mut environment = fixed_environment();
    environment.extend(configured_environment(root, project)?);
    Ok(environment)
}

/// Configured `env.json` values to redact at the CLI boundary. The fixed
/// `PATH`/`HOME`/`LANG`/`TERM` entries are never treated as secrets. A missing
/// or invalid env file yields an empty list: it is never a new typed failure,
/// and the command that actually needs the env already reports its own error.
pub(crate) fn configured_secret_values(
    root: &Path,
    project: &ProjectConfig,
) -> CliResult<Vec<String>> {
    Ok(configured_environment(root, project)
        .unwrap_or_default()
        .into_iter()
        .map(|(_, value)| value.to_string_lossy().into_owned())
        .collect())
}

fn valid_env_key(key: &str) -> Result<(), ()> {
    let mut bytes = key.bytes();
    match bytes.next() {
        Some(first) if first.is_ascii_alphabetic() || first == b'_' => {}
        _ => return Err(()),
    }
    if key.len() > MAX_ENV_KEY_LEN {
        return Err(());
    }
    if !bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') {
        return Err(());
    }
    Ok(())
}

struct ScriptOutput {
    code: i32,
    stdout: Vec<u8>,
}

fn run_script(
    script: &Path,
    root: &Path,
    project_id: &str,
    environment: &[(OsString, OsString)],
) -> CliResult<ScriptOutput> {
    let mut command = Command::new(script);
    command
        .arg("--project")
        .arg(project_id)
        .arg("--json")
        .current_dir(root)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in environment {
        command.env(key, value);
    }
    let mut child = command
        .spawn()
        .map_err(|_| CliError::new("preflight_unavailable", "preflight script could not start"))?;
    let stdout = child.stdout.take().ok_or_else(|| {
        CliError::new("preflight_unavailable", "preflight script could not start")
    })?;
    let stderr = child.stderr.take().ok_or_else(|| {
        CliError::new("preflight_unavailable", "preflight script could not start")
    })?;
    let drain = std::thread::spawn(move || {
        let _ = read_capped(stderr, MAX_STDERR_BYTES);
    });
    let (stdout, exceeded) = match read_capped(stdout, MAX_STDOUT_BYTES) {
        Ok(captured) => captured,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            let _ = drain.join();
            return Err(CliError::new(
                "preflight_unavailable",
                "preflight output could not be read",
            ));
        }
    };
    let status = child
        .wait()
        .map_err(|_| CliError::new("preflight_unavailable", "preflight script could not finish"))?;
    let _ = drain.join();
    if exceeded {
        return Err(CliError::new(
            "preflight_output_limit",
            "preflight output exceeded its limit",
        ));
    }
    let code = status
        .code()
        .ok_or_else(|| CliError::new("preflight_signal", "preflight script was signalled"))?;
    Ok(ScriptOutput { code, stdout })
}

/// Drains a pipe, keeping at most `cap + 1` bytes and reporting whether the
/// limit was exceeded. The full stream is always consumed so the child cannot
/// block on a full pipe.
pub(crate) fn read_capped(mut reader: impl Read, cap: u64) -> std::io::Result<(Vec<u8>, bool)> {
    let mut stored = Vec::new();
    let mut total: u64 = 0;
    let mut buffer = [0_u8; 8192];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        total = total.saturating_add(read as u64);
        if (stored.len() as u64) <= cap {
            let room = (cap + 1).saturating_sub(stored.len() as u64) as usize;
            stored.extend_from_slice(&buffer[..read.min(room)]);
        }
    }
    Ok((stored, total > cap))
}

fn parse_report(stdout: &[u8]) -> CliResult<PreflightReport> {
    let text = std::str::from_utf8(stdout)
        .map_err(|_| CliError::new("preflight_invalid", "preflight report is invalid"))?
        .trim();
    if text.is_empty() {
        return Err(CliError::new(
            "preflight_invalid",
            "preflight report is invalid",
        ));
    }
    serde_json::from_str(text)
        .map_err(|_| CliError::new("preflight_invalid", "preflight report is invalid"))
}

fn validate_report(report: &PreflightReport) -> CliResult<()> {
    if report.checks.len() > MAX_CHECKS {
        return Err(CliError::new(
            "preflight_invalid",
            "preflight report is invalid",
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for check in &report.checks {
        if !valid_check_id(&check.id) || !seen.insert(check.id.as_str()) {
            return Err(CliError::new(
                "preflight_invalid",
                "preflight report is invalid",
            ));
        }
        if !valid_text(&check.message, MAX_MESSAGE_LEN) {
            return Err(CliError::new(
                "preflight_invalid",
                "preflight report is invalid",
            ));
        }
        if let Some(next_action) = &check.next_action {
            if !valid_text(next_action, MAX_NEXT_ACTION_LEN) {
                return Err(CliError::new(
                    "preflight_invalid",
                    "preflight report is invalid",
                ));
            }
        }
    }
    if !valid_text(&report.drift.summary, MAX_SUMMARY_LEN) {
        return Err(CliError::new(
            "preflight_invalid",
            "preflight report is invalid",
        ));
    }
    let all_pass = report
        .checks
        .iter()
        .all(|check| check.status == CheckStatus::Pass);
    let clean = report.drift.status == DriftStatus::Clean;
    if report.ok {
        if report.checks.is_empty() || !all_pass || !clean {
            return Err(contradiction());
        }
    } else if all_pass && clean {
        return Err(contradiction());
    }
    Ok(())
}

fn contradiction() -> CliError {
    CliError::new(
        "preflight_contradiction",
        "preflight report contradicts its own result",
    )
}

fn valid_check_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_CHECK_ID_LEN
        && id.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        })
}

fn valid_text(text: &str, max: usize) -> bool {
    !text.is_empty() && text.len() <= max && !text.chars().any(char::is_control)
}

fn classify(report: &PreflightReport, code: i32) -> CliResult<()> {
    match code {
        0 if report.ok => Ok(()),
        0 => Err(contradiction()),
        2 => {
            let failing: Vec<&str> = report
                .checks
                .iter()
                .filter(|check| check.status == CheckStatus::Fail)
                .map(|check| check.id.as_str())
                .take(MAX_REPORTED_CHECKS)
                .collect();
            if report.ok || failing.is_empty() {
                return Err(CliError::new(
                    "preflight_mismatch",
                    "preflight exit code does not match its report",
                ));
            }
            Err(CliError::new(
                "preflight_failed",
                format!("preflight reported failing checks: {}", failing.join(", ")),
            ))
        }
        3 => {
            let unknown: Vec<&str> = report
                .checks
                .iter()
                .filter(|check| check.status == CheckStatus::Unknown)
                .map(|check| check.id.as_str())
                .take(MAX_REPORTED_CHECKS)
                .collect();
            if report.ok || unknown.is_empty() {
                return Err(CliError::new(
                    "preflight_mismatch",
                    "preflight exit code does not match its report",
                ));
            }
            Err(CliError::new(
                "preflight_unknown",
                format!("preflight could not verify checks: {}", unknown.join(", ")),
            ))
        }
        other => Err(CliError::new(
            "preflight_exit",
            format!("preflight script exited with status {other}"),
        )),
    }
}

//! The `SummriseRepair` task: its expected native action, the ensure decision, its health read and
//! the task runner. One definition shared by the installer, the device start hook and the launcher.
//!
//! The task action is `<install>\summrise-ops.exe` with
//! `repair --install <install> --data <data> --port <port> --seed-sidecar <seed>`. A matching task
//! is left alone — including a disabled one, because disabling the task is how an operator keeps a
//! machine down on purpose. A missing or stale action (for example the old `repair.cmd` one) is
//! re-registered. No `repair.cmd`, no `schtasks`, no PowerShell.
//!
//! Public API (stable names used by `summrise-device` and `summrise-launch`):
//! [`RepairConfig`], [`EnsureOutcome`], [`ensure_task`], [`task_action`], [`health`], [`TASK_NAME`].

// Windows-only helpers are dead code on non-Windows builds; the library still compiles and
// tests there, and the CLI reports `unsupported_platform`.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::args::{join_windows_args, normalize_win_path};
use crate::error::{ok, CliError, CliResult};
use crate::task::{TaskAction, TaskRegistration, TaskTrigger};

/// The repair task's name.
pub const TASK_NAME: &str = "SummriseRepair";
/// The service the repair task keeps alive.
pub const SERVICE_NAME: &str = "SummriseLaunch";
/// The launcher binary (an own binary) run when the service is missing.
pub const LAUNCHER_FILE: &str = "summrise-launch.exe";
/// The native runner binary.
pub const OPS_FILE: &str = "summrise-ops.exe";
/// The log the runner appends UTC-stamped lines to.
pub const LOG_FILE: &str = "repair-task.log";
/// The launcher's sidecar seed filename.
pub const SEED_SIDECAR_FILE: &str = "summrise-device.sidecar.json";
/// The legacy install root a repair tick must not mint a fresh token from before the installer's
/// migration (the old `repair.cmd` passed it for the same reason).
pub const DEFAULT_MIGRATE_FROM: &str = "C:\\ProgramData\\Summrise";

/// The repair task's repeat interval in minutes and its execution time limit.
pub const REPAIR_INTERVAL_MINUTES: u32 = 5;
pub const REPAIR_TIME_LIMIT_MINUTES: u32 = 5;

/// How long `repair run` waits for the service to start, and for the launcher to install it.
pub const SERVICE_START_TIMEOUT_MS: u64 = 30_000;
pub const LAUNCHER_TIMEOUT_MS: u64 = 120_000;

/// Everything the repair task action is built from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepairConfig {
    pub install: PathBuf,
    pub data: PathBuf,
    pub port: u16,
    /// The legacy install root the repair tick migrates from, defaulting to
    /// `C:\ProgramData\Summrise`.
    pub migrate_from: PathBuf,
    /// Defaults to `<install>\summrise-device.sidecar.json`.
    pub seed_sidecar: PathBuf,
}

impl RepairConfig {
    /// Build a config with the default seed sidecar path under `install`.
    pub fn new(install: impl Into<PathBuf>, data: impl Into<PathBuf>, port: u16) -> Self {
        let install = install.into();
        let seed_sidecar = install.join(SEED_SIDECAR_FILE);
        RepairConfig {
            install,
            data: data.into(),
            port,
            migrate_from: PathBuf::from(DEFAULT_MIGRATE_FROM),
            seed_sidecar,
        }
    }

    /// Override the legacy install root the repair tick migrates from.
    pub fn with_migrate_from(mut self, migrate_from: impl Into<PathBuf>) -> Self {
        self.migrate_from = migrate_from.into();
        self
    }

    /// Override the seed sidecar path.
    pub fn with_seed_sidecar(mut self, seed_sidecar: impl Into<PathBuf>) -> Self {
        self.seed_sidecar = seed_sidecar.into();
        self
    }

    pub fn ops_exe(&self) -> PathBuf {
        self.install.join(OPS_FILE)
    }

    pub fn launcher_exe(&self) -> PathBuf {
        self.install.join(LAUNCHER_FILE)
    }

    pub fn log_path(&self) -> PathBuf {
        self.install.join(LOG_FILE)
    }
}

/// What `ensure_task` did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnsureOutcome {
    /// Registered with exactly the expected action; left untouched (enabled or disabled).
    Current,
    /// Was absent and is now registered.
    Registered,
    /// Existed with a different action (for example `repair.cmd`) and was replaced.
    ReRegistered,
    /// The Task Scheduler operation failed; the string names the reason.
    Failed(String),
}

impl EnsureOutcome {
    /// The stable string for JSON and logs.
    pub fn as_str(&self) -> &'static str {
        match self {
            EnsureOutcome::Current => "current",
            EnsureOutcome::Registered => "registered",
            EnsureOutcome::ReRegistered => "re_registered",
            EnsureOutcome::Failed(_) => "failed",
        }
    }
}

/// The expected task action: exe = `<install>\summrise-ops.exe`, arguments = the native repair
/// command line built with standard Windows argv quoting.
pub fn task_action(config: &RepairConfig) -> TaskAction {
    TaskAction {
        path: config.ops_exe().display().to_string(),
        arguments: repair_arguments(
            &config.install.display().to_string(),
            &config.data.display().to_string(),
            config.port,
            &config.migrate_from.display().to_string(),
            &config.seed_sidecar.display().to_string(),
        ),
    }
}

/// The repair command line, with the same quoting for every caller so expected and current actions
/// compare byte for byte.
pub fn repair_arguments(
    install: &str,
    data: &str,
    port: u16,
    migrate_from: &str,
    seed_sidecar: &str,
) -> String {
    let port = port.to_string();
    join_windows_args([
        "repair",
        "--install",
        install,
        "--data",
        data,
        "--port",
        &port,
        "--migrate-from",
        migrate_from,
        "--seed-sidecar",
        seed_sidecar,
    ])
}

/// Whether a registered action is the expected one: the exe path compares case-insensitively as a
/// Windows path (quotes and trailing separators ignored), the arguments string exactly.
pub fn action_matches(current: &TaskAction, expected: &TaskAction) -> bool {
    !current.path.is_empty()
        && normalize_win_path(&current.path) == normalize_win_path(&expected.path)
        && current.arguments == expected.arguments
}

fn repair_registration(config: &RepairConfig) -> TaskRegistration {
    TaskRegistration {
        name: TASK_NAME.to_owned(),
        action: task_action(config),
        principal: crate::task::Principal::System,
        run_level: crate::task::RunLevel::Highest,
        trigger: TaskTrigger::Minute(REPAIR_INTERVAL_MINUTES),
        time_limit_minutes: Some(REPAIR_TIME_LIMIT_MINUTES),
        replace: true,
    }
}

/// Query the task; register it only when it is absent or its action is not the expected native
/// action. Never toggles `Enabled`.
pub fn ensure_task(config: &RepairConfig) -> EnsureOutcome {
    #[cfg(windows)]
    {
        let expected = task_action(config);
        match crate::task::query(TASK_NAME) {
            Ok(Some(info)) => {
                let matches = info
                    .action
                    .as_ref()
                    .map(|current| action_matches(current, &expected))
                    .unwrap_or(false);
                if matches {
                    EnsureOutcome::Current
                } else {
                    match crate::task::register(&repair_registration(config)) {
                        Ok(()) => EnsureOutcome::ReRegistered,
                        Err(error) => {
                            EnsureOutcome::Failed(format!("{}: {}", error.code, error.message))
                        }
                    }
                }
            }
            Ok(None) => match crate::task::register(&repair_registration(config)) {
                Ok(()) => EnsureOutcome::Registered,
                Err(error) => EnsureOutcome::Failed(format!("{}: {}", error.code, error.message)),
            },
            Err(error) => EnsureOutcome::Failed(format!("{}: {}", error.code, error.message)),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = config;
        EnsureOutcome::Failed(format!(
            "unsupported_platform: the repair task needs Windows Task Scheduler; this build runs on {}",
            std::env::consts::OS
        ))
    }
}

/// The task's health for `host.facts.repair_task`:
/// `{registered:false}` or `{registered:true,last_run_ms?,last_result?,next_run_ms?}`.
///
/// `None` means the Task Scheduler could not be asked (the runtime omits the section); an absent
/// task is `Some({"registered":false})` and a fact. Never-run and absent next-run moments are
/// omitted, matching the old PowerShell health document.
pub fn health() -> Option<Value> {
    #[cfg(windows)]
    {
        match crate::task::query(TASK_NAME) {
            Ok(None) => Some(json!({ "registered": false })),
            Ok(Some(info)) => {
                let mut document = serde_json::Map::new();
                document.insert("registered".to_owned(), Value::Bool(true));
                if let Some(last_run_ms) = info.last_run_ms {
                    document.insert("last_run_ms".to_owned(), json!(last_run_ms));
                }
                if let Some(last_result) = info.last_result {
                    document.insert("last_result".to_owned(), json!(last_result));
                }
                if let Some(next_run_ms) = info.next_run_ms {
                    document.insert("next_run_ms".to_owned(), json!(next_run_ms));
                }
                Some(Value::Object(document))
            }
            Err(_) => None,
        }
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Append one UTC-stamped line to `<install>\repair-task.log`. Logging is best effort: a missing
/// install directory is reported on stderr, never allowed to hide the repair action's own result.
fn append_log(config: &RepairConfig, message: &str) {
    use std::io::Write;
    let line = format!("{} repair: {}\n", crate::timeutil::now_iso_utc(), message);
    let log_path = config.log_path();
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
    {
        Ok(mut file) => {
            let _ = file.write_all(line.as_bytes());
            let _ = file.flush();
        }
        Err(error) => eprintln!(
            "summrise-ops: cannot write repair log {}: {error}",
            log_path.display()
        ),
    }
}

/// `repair run`: the native runner the 5-minute task executes.
///
/// Service through SCM: running -> done; stopped -> start and wait; missing -> spawn the own
/// `<install>\summrise-launch.exe --install-service --install ... --data ... --migrate-from ...
/// --seed-sidecar ... --port ...` binary (no shell) and wait for it. One UTC-stamped line per
/// step in
/// `<install>\repair-task.log`.
#[cfg(windows)]
pub fn run(config: &RepairConfig) -> CliResult<Value> {
    let log = config.log_path().display().to_string();
    append_log(config, "tick started");
    let status = match crate::service::status(SERVICE_NAME) {
        Ok(status) => status,
        Err(error) => {
            append_log(config, &format!("service query failed: {}", error.message));
            return Err(error.with_extra(json!({
                "action": "failed",
                "service": SERVICE_NAME,
                "log": log,
            })));
        }
    };
    let exists = status["exists"].as_bool().unwrap_or(false);
    let state = status["state"].as_str().unwrap_or("unknown").to_owned();
    if exists && state == "running" {
        append_log(config, "service SummriseLaunch is already running");
        return Ok(ok(json!({
            "action": "running",
            "service": SERVICE_NAME,
            "state": "running",
            "log": log,
        })));
    }
    if exists {
        match crate::service::start(SERVICE_NAME, SERVICE_START_TIMEOUT_MS) {
            Ok(started) => {
                let state = started["state"].as_str().unwrap_or("running").to_owned();
                append_log(
                    config,
                    &format!("started service SummriseLaunch (state {state})"),
                );
                return Ok(ok(json!({
                    "action": "started",
                    "service": SERVICE_NAME,
                    "state": state,
                    "attempts": started["attempts"].clone(),
                    "log": log,
                })));
            }
            Err(error) => {
                append_log(
                    config,
                    &format!("failed to start service SummriseLaunch: {}", error.message),
                );
                return Err(error.with_extra(json!({
                    "action": "failed",
                    "service": SERVICE_NAME,
                    "log": log,
                })));
            }
        }
    }
    // The service is not registered: run the launcher's tested --install-service path.
    let launcher = config.launcher_exe();
    let launcher_text = launcher.display().to_string();
    append_log(
        config,
        &format!("service SummriseLaunch is missing; running {launcher_text} --install-service"),
    );
    match spawn_launcher(config, LAUNCHER_TIMEOUT_MS) {
        Ok(exit_code) => {
            append_log(config, &format!("launcher exited with code {exit_code}"));
            Ok(ok(json!({
                "action": "registered",
                "service": SERVICE_NAME,
                "launcher": launcher_text,
                "exit_code": exit_code,
                "log": log,
            })))
        }
        Err(error) => {
            append_log(config, &format!("launcher failed: {}", error.message));
            Err(error.with_extra(json!({
                "action": "failed",
                "service": SERVICE_NAME,
                "log": log,
            })))
        }
    }
}

#[cfg(not(windows))]
pub fn run(_config: &RepairConfig) -> CliResult<Value> {
    Err(CliError::unsupported("repair run"))
}

/// Spawn the own launcher binary with the install-service arguments and wait for it, with a
/// timeout. No shell is involved: `Command::new(<install>\summrise-launch.exe)` with an explicit
/// argv and `CREATE_NO_WINDOW`.
#[cfg(windows)]
fn spawn_launcher(config: &RepairConfig, timeout_ms: u64) -> CliResult<i32> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let launcher = config.launcher_exe();
    if !launcher.is_file() {
        return Err(CliError::failure(
            "launcher_missing",
            format!(
                "cannot install the service: {} does not exist",
                launcher.display()
            ),
        ));
    }
    let mut child = Command::new(&launcher)
        .arg("--install-service")
        .arg("--install")
        .arg(&config.install)
        .arg("--data")
        .arg(&config.data)
        .arg("--migrate-from")
        .arg(&config.migrate_from)
        .arg("--seed-sidecar")
        .arg(&config.seed_sidecar)
        .arg("--port")
        .arg(config.port.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|error| {
            CliError::failure(
                "launcher_spawn_failed",
                format!("cannot start {}: {error}", launcher.display()),
            )
        })?;
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return Ok(status.code().unwrap_or(-1));
            }
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CliError::failure(
                    "launcher_wait_failed",
                    format!("cannot wait for {}: {error}", launcher.display()),
                ));
            }
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(CliError::failure(
                "launcher_timeout",
                format!(
                    "{} --install-service did not finish within {timeout_ms} ms",
                    launcher.display()
                ),
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The CLI document for `repair register`.
pub fn register_outcome_document(
    config: &RepairConfig,
    outcome: &EnsureOutcome,
) -> CliResult<Value> {
    match outcome {
        EnsureOutcome::Failed(reason) => {
            if reason.starts_with("unsupported_platform") {
                return Err(CliError::failure("unsupported_platform", reason.clone())
                    .with_extra(json!({ "outcome": "failed", "task": TASK_NAME })));
            }
            let exit = if reason.starts_with("access_denied") {
                crate::error::EXIT_REFUSED
            } else {
                crate::error::EXIT_FAILURE
            };
            let action = task_action(config).as_json();
            Err(
                CliError::new(exit, "repair_register_failed", reason.clone()).with_extra(json!({
                    "outcome": "failed",
                    "task": TASK_NAME,
                    "action": action,
                })),
            )
        }
        other => Ok(ok(json!({
            "outcome": other.as_str(),
            "task": TASK_NAME,
            "action": task_action(config).as_json(),
        }))),
    }
}

/// The `repair` arguments as a list, exposed for tests and for launchers that want to log them.
pub fn repair_argv(config: &RepairConfig) -> Vec<String> {
    vec![
        "repair".to_owned(),
        "--install".to_owned(),
        config.install.display().to_string(),
        "--data".to_owned(),
        config.data.display().to_string(),
        "--port".to_owned(),
        config.port.to_string(),
        "--migrate-from".to_owned(),
        config.migrate_from.display().to_string(),
        "--seed-sidecar".to_owned(),
        config.seed_sidecar.display().to_string(),
    ]
}

/// Whether a path is the install's ops runner (used by tests of the action identity).
pub fn is_ops_runner_path(path: &Path) -> bool {
    path.file_name()
        .map(|name| name.to_string_lossy().eq_ignore_ascii_case(OPS_FILE))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expected_arguments_quote_install_paths_with_spaces() {
        let arguments = repair_arguments(
            "C:\\Program Files\\Summrise",
            "C:\\Program Files\\Summrise\\data",
            18080,
            "C:\\ProgramData\\Summrise",
            "C:\\Program Files\\Summrise\\summrise-device.sidecar.json",
        );
        assert_eq!(
            arguments,
            "repair --install \"C:\\Program Files\\Summrise\" --data \"C:\\Program Files\\Summrise\\data\" --port 18080 --migrate-from C:\\ProgramData\\Summrise --seed-sidecar \"C:\\Program Files\\Summrise\\summrise-device.sidecar.json\""
        );
    }

    #[test]
    fn expected_arguments_leave_unspaced_paths_unquoted() {
        let arguments = repair_arguments(
            "C:\\Summrise",
            "C:\\Summrise\\data",
            18080,
            "C:\\ProgramData\\Summrise",
            "C:\\Summrise\\summrise-device.sidecar.json",
        );
        assert_eq!(
            arguments,
            "repair --install C:\\Summrise --data C:\\Summrise\\data --port 18080 --migrate-from C:\\ProgramData\\Summrise --seed-sidecar C:\\Summrise\\summrise-device.sidecar.json"
        );
    }

    #[test]
    fn config_defaults_the_seed_sidecar_under_install() {
        let config = RepairConfig::new("C:\\Summrise", "C:\\Summrise\\data", 18080);
        assert!(config
            .seed_sidecar
            .ends_with("summrise-device.sidecar.json"));
        assert_eq!(config.migrate_from, PathBuf::from(DEFAULT_MIGRATE_FROM));
        assert!(config.ops_exe().ends_with("summrise-ops.exe"));
        assert!(config.launcher_exe().ends_with("summrise-launch.exe"));
        assert_eq!(
            task_action(&config).arguments,
            repair_arguments(
                &config.install.display().to_string(),
                &config.data.display().to_string(),
                18080,
                &config.migrate_from.display().to_string(),
                &config.seed_sidecar.display().to_string()
            )
        );
    }

    #[test]
    fn config_override_changes_the_migrate_from_argument() {
        let config = RepairConfig::new("C:\\Summrise", "C:\\Summrise\\data", 18080)
            .with_migrate_from("D:\\Legacy\\Summrise");
        assert_eq!(
            task_action(&config).arguments,
            repair_arguments(
                &config.install.display().to_string(),
                &config.data.display().to_string(),
                18080,
                "D:\\Legacy\\Summrise",
                &config.seed_sidecar.display().to_string()
            )
        );
        assert!(task_action(&config)
            .arguments
            .contains("--migrate-from D:\\Legacy\\Summrise"));
    }

    #[test]
    fn action_identity_ignores_path_case_and_quotes_but_not_arguments() {
        let expected = TaskAction {
            path: "C:\\Program Files\\Summrise\\summrise-ops.exe".into(),
            arguments: "repair --install x".into(),
        };
        let same = TaskAction {
            path: "\"c:\\program files\\summrise\\summrise-ops.exe\"".into(),
            arguments: "repair --install x".into(),
        };
        assert!(action_matches(&same, &expected));
        let old = TaskAction {
            path: "C:\\Program Files\\Summrise\\repair.cmd".into(),
            arguments: String::new(),
        };
        assert!(!action_matches(&old, &expected));
        let wrong_args = TaskAction {
            path: expected.path.clone(),
            arguments: "repair --install y".into(),
        };
        assert!(!action_matches(&wrong_args, &expected));
        assert!(!action_matches(
            &TaskAction {
                path: String::new(),
                arguments: expected.arguments.clone(),
            },
            &expected
        ));
    }

    #[test]
    fn outcome_names_are_stable() {
        assert_eq!(EnsureOutcome::Current.as_str(), "current");
        assert_eq!(EnsureOutcome::Registered.as_str(), "registered");
        assert_eq!(EnsureOutcome::ReRegistered.as_str(), "re_registered");
        assert_eq!(EnsureOutcome::Failed("x".into()).as_str(), "failed");
    }

    #[test]
    fn repair_argv_matches_the_action_arguments() {
        let config = RepairConfig::new("C:\\Summrise", "C:\\Summrise\\data", 18080);
        assert_eq!(
            join_windows_args(repair_argv(&config)),
            task_action(&config).arguments
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn non_windows_ensure_and_health_report_unsupported() {
        let config = RepairConfig::new("/opt/summrise", "/opt/summrise/data", 18080);
        match ensure_task(&config) {
            EnsureOutcome::Failed(reason) => assert!(reason.contains("unsupported_platform")),
            other => panic!("unexpected outcome: {other:?}"),
        }
        assert!(health().is_none());
        assert_eq!(run(&config).unwrap_err().exit, 4);
    }
}

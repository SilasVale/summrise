#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use serde_json::{json, Value};
use summrise_kiln::{
    run_preflight as kiln_run_preflight, run_projects, CliResult, DriftStatus, PreflightReport,
    WorkConfig,
};

static NEXT: AtomicU64 = AtomicU64::new(0);

/// Serializes fixture creation against forks.
///
/// A thread that forks while another thread has a script open for writing hands
/// the write descriptor to its child, and that child's `execve` of the script
/// then fails `ETXTBSY` ("Text file busy") even though the file is complete.
/// Measured under load on 2026-12-13: a child of this test process held the
/// write fd of a script another test had just written. The suite is flake-free
/// single-threaded and failed about one run in ten with six threads, so every
/// write and every fork here takes this one lock.
static FORK_LOCK: Mutex<()> = Mutex::new(());

fn fork_guard() -> MutexGuard<'static, ()> {
    FORK_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// [`kiln_run_preflight`] under the fork lock: the library spawns the script.
fn run_preflight(config: &WorkConfig, project_id: &str) -> CliResult<PreflightReport> {
    let _guard = fork_guard();
    kiln_run_preflight(config, project_id)
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "kiln-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// Writes an owner-only file, as the CLI requires for its config and env files.
fn write_owner_file(path: &Path, contents: &str) {
    fs::write(path, contents).unwrap();
    set_mode(path, 0o600);
}

fn write_env(dir: &Path, contents: &str) -> PathBuf {
    let path = dir.join("env.json");
    write_owner_file(&path, contents);
    path
}

fn make_config(root: &Path, script: &str, env_file: Option<&str>) -> WorkConfig {
    WorkConfig::from_value(json!({
        "version": 1,
        "projects": {
            "alpha": {
                "root": root.display().to_string(),
                "preflight_script": script,
                "build_script": "build.sh",
                "package_mode": false,
                "allowed_packages": [],
                "artifact_globs": ["out/*.bin"],
                "env_file": env_file,
                "allow_empty_artifacts": false
            }
        }
    }))
    .unwrap()
}

fn script(root: &Path, name: &str, body: &str) {
    let _guard = fork_guard();
    let path = root.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    set_mode(&path, 0o755);
}

fn write_projects_config(dir: &Path, root: &Path, script: &str, env_file: Option<&str>) -> PathBuf {
    let path = dir.join("projects.json");
    write_owner_file(
        &path,
        &json!({
            "version": 1,
            "projects": {
                "alpha": {
                    "root": root.display().to_string(),
                    "preflight_script": script,
                    "build_script": "build.sh",
                    "package_mode": false,
                    "allowed_packages": [],
                    "artifact_globs": ["out/*.bin"],
                    "env_file": env_file,
                    "allow_empty_artifacts": false
                }
            }
        })
        .to_string(),
    );
    path
}

fn run_cli(config: &Path, args: &[&str]) -> Output {
    run_cli_with_env(config, args, &[])
}

/// Runs the shipped CLI with extra environment variables set in the CLI's own process.
fn run_cli_with_env(config: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let _guard = fork_guard();
    std::process::Command::new(env!("CARGO_BIN_EXE_kiln"))
        .env("KILN_CONFIG", config)
        .envs(env.iter().copied())
        .args(args)
        .output()
        .unwrap()
}

fn stdout_json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
        panic!(
            "stdout is not one JSON value: {}",
            String::from_utf8_lossy(&output.stdout)
        )
    })
}

const VALID_JSON: &str = r#"{"ok":true,"checks":[{"id":"toolchain","status":"pass","message":"make found","next_action":null}],"drift":{"status":"clean","summary":"repository matches anchors"}}"#;

const FAILING_JSON: &str = r#"{"ok":false,"checks":[{"id":"toolchain","status":"fail","message":"rustc is missing","next_action":"install rust-toolchain"}],"drift":{"status":"clean","summary":"repository matches anchors"}}"#;

const UNKNOWN_JSON: &str = r#"{"ok":false,"checks":[{"id":"toolchain","status":"unknown","message":"toolchain probe timed out","next_action":"retry the probe"}],"drift":{"status":"clean","summary":"repository matches anchors"}}"#;

#[test]
fn projects_list_is_configured_only_and_never_echoes_roots() {
    let temp = TempDir::new("projects");
    let root = temp.0.join("root");
    fs::create_dir_all(&root).unwrap();
    let config = make_config(&root, "preflight.sh", None);
    let projects = run_projects(&config).unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].id, "alpha");
    assert!(projects[0].root_present);
    assert!(!projects[0].package_mode);
    let text = serde_json::to_string(&projects).unwrap();
    assert!(!text.contains(root.to_str().unwrap()), "{text}");

    let missing = temp.0.join("missing");
    let projects = run_projects(&make_config(&missing, "preflight.sh", None)).unwrap();
    assert!(!projects[0].root_present);
}

#[test]
fn unknown_project_is_refused() {
    let temp = TempDir::new("unknown");
    let config = make_config(&temp.0, "preflight.sh", None);
    let error = run_preflight(&config, "missing").unwrap_err();
    assert!(error.to_string().contains("unknown project"));
}

#[test]
fn preflight_uses_exact_argv_and_parses_a_valid_report() {
    let temp = TempDir::new("argv");
    script(
        &temp.0,
        "preflight.sh",
        &format!("printf '%s\\n' \"$@\" > argv.txt\nprintf '%s\\n' '{VALID_JSON}'"),
    );
    let config = make_config(&temp.0, "preflight.sh", None);
    let report = run_preflight(&config, "alpha").unwrap();
    assert!(report.ok);
    assert_eq!(report.checks[0].id, "toolchain");
    assert_eq!(report.drift.status, DriftStatus::Clean);
    assert_eq!(
        fs::read_to_string(temp.0.join("argv.txt")).unwrap(),
        "--project\nalpha\n--json\n"
    );
}

#[test]
fn preflight_exit_two_three_invalid_json_and_missing_fields_fail_closed() {
    for (name, body) in [
        ("exit2.sh", format!("printf '%s\\n' '{VALID_JSON}'\nexit 2")),
        ("exit3.sh", format!("printf '%s\\n' '{VALID_JSON}'\nexit 3")),
        ("invalid.sh", "printf '%s\\n' 'not-json'".to_owned()),
        ("missing.sh", r#"printf '%s\n' '{"ok":true}'"#.to_owned()),
        (
            "contradiction.sh",
            r#"printf '%s\n' '{"ok":false,"checks":[],"drift":{"status":"clean","summary":"x"}}'"#
                .to_owned(),
        ),
    ] {
        let temp = TempDir::new(name.trim_end_matches(".sh"));
        script(&temp.0, name, body.as_str());
        let config = make_config(&temp.0, name, None);
        assert!(run_preflight(&config, "alpha").is_err(), "{name}");
    }
}

#[test]
fn exit_two_with_a_failing_report_is_preflight_failed() {
    let temp = TempDir::new("exit2-classified");
    script(
        &temp.0,
        "preflight.sh",
        &format!("printf '%s\\n' '{FAILING_JSON}'\nexit 2"),
    );
    let config = make_config(&temp.0, "preflight.sh", None);
    let error = run_preflight(&config, "alpha").unwrap_err();
    assert_eq!(error.code(), "preflight_failed");
}

#[test]
fn exit_three_with_an_unknown_report_is_preflight_unknown() {
    let temp = TempDir::new("exit3-classified");
    script(
        &temp.0,
        "preflight.sh",
        &format!("printf '%s\\n' '{UNKNOWN_JSON}'\nexit 3"),
    );
    let config = make_config(&temp.0, "preflight.sh", None);
    let error = run_preflight(&config, "alpha").unwrap_err();
    assert_eq!(error.code(), "preflight_unknown");
}

#[test]
fn a_report_omitting_next_action_fails_closed() {
    let temp = TempDir::new("missing-next-action");
    script(
        &temp.0,
        "preflight.sh",
        r#"printf '%s\n' '{"ok":true,"checks":[{"id":"toolchain","status":"pass","message":"make found"}],"drift":{"status":"clean","summary":"repository matches anchors"}}'"#,
    );
    let config = make_config(&temp.0, "preflight.sh", None);
    let error = run_preflight(&config, "alpha").unwrap_err();
    assert_eq!(error.code(), "preflight_invalid");
}

#[test]
fn the_broader_environment_is_not_inherited() {
    // Prove non-inheritance at the process boundary instead of mutating this test process's own
    // environment: the CLI is started with the marker set, and the preflight script (a grandchild)
    // exits 9 if it ever sees it. A passing envelope therefore means the CLI cleared the inherited
    // environment before spawning the script, exactly as the build contract states. Using
    // `std::env::set_var` here would be a data race with the other tests in this binary and would
    // not prove anything about the spawned script's environment.
    let temp = TempDir::new("env-clear");
    let root = temp.0.join("root");
    fs::create_dir_all(&root).unwrap();
    script(
        &root,
        "preflight.sh",
        &format!("test -z \"$KILN_TEST_MARKER\" || exit 9\nprintf '%s\\n' '{VALID_JSON}'"),
    );
    let config = write_projects_config(&temp.0, &root, "preflight.sh", None);
    let output = run_cli_with_env(
        &config,
        &["--json", "preflight", "--project", "alpha"],
        &[("KILN_TEST_MARKER", "leaked")],
    );
    assert_eq!(
        output.status.code(),
        Some(0),
        "the preflight script must not inherit the CLI's environment: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let value = stdout_json(&output);
    assert_eq!(value["ok"], json!(true));
    assert_eq!(value["kind"], json!("preflight"));
    assert_eq!(value["data"]["checks"][0]["id"], json!("toolchain"));
}

#[test]
fn a_script_symlink_outside_the_project_is_refused_before_spawn() {
    let temp = TempDir::new("symlink");
    let root = temp.0.join("root");
    fs::create_dir_all(&root).unwrap();
    let outside = temp.0.join("outside.sh");
    fs::write(
        &outside,
        format!("#!/bin/sh\nprintf '%s\\n' '{VALID_JSON}'\n"),
    )
    .unwrap();
    set_mode(&outside, 0o755);
    std::os::unix::fs::symlink(&outside, root.join("preflight.sh")).unwrap();
    let config = make_config(&root, "preflight.sh", None);
    assert!(run_preflight(&config, "alpha").is_err());
}

#[test]
fn secret_env_values_never_appear_in_errors() {
    let temp = TempDir::new("secret");
    write_env(&temp.0, r#"{"SECRET":"super-secret-value"}"#);
    script(
        &temp.0,
        "preflight.sh",
        "printf '%s\\n' \"$SECRET\" >&2\nexit 1",
    );
    let config = make_config(&temp.0, "preflight.sh", Some("env.json"));
    let error = run_preflight(&config, "alpha").unwrap_err();
    let text = error.to_string();
    assert!(!text.contains("super-secret-value"), "{text}");
}

#[test]
fn missing_env_file_fails_closed() {
    let temp = TempDir::new("missing-env");
    script(
        &temp.0,
        "preflight.sh",
        &format!("printf '%s\\n' '{VALID_JSON}'"),
    );
    let config = make_config(&temp.0, "preflight.sh", Some("env.json"));
    assert!(run_preflight(&config, "alpha").is_err());
}

#[test]
fn declared_env_file_values_reach_the_script() {
    let temp = TempDir::new("declared-env");
    write_env(&temp.0, r#"{"SECRET":"super-secret-value"}"#);
    script(
        &temp.0,
        "preflight.sh",
        &format!("test -n \"$SECRET\" || exit 9\nprintf '%s\\n' '{VALID_JSON}'"),
    );
    let config = make_config(&temp.0, "preflight.sh", Some("env.json"));
    assert!(run_preflight(&config, "alpha").unwrap().ok);
}

#[test]
fn env_file_with_open_permissions_is_refused() {
    let temp = TempDir::new("env-perms");
    let path = temp.0.join("env.json");
    fs::write(&path, r#"{"SECRET":"super-secret-value"}"#).unwrap();
    set_mode(&path, 0o644);
    script(
        &temp.0,
        "preflight.sh",
        &format!("printf '%s\\n' '{VALID_JSON}'"),
    );
    let config = make_config(&temp.0, "preflight.sh", Some("env.json"));
    let error = run_preflight(&config, "alpha").unwrap_err();
    assert_eq!(error.code(), "insecure_permissions");
}

#[test]
fn env_file_symlink_outside_the_project_is_refused() {
    let temp = TempDir::new("env-symlink");
    let root = temp.0.join("root");
    fs::create_dir_all(&root).unwrap();
    let outside = temp.0.join("outside-env.json");
    write_owner_file(&outside, r#"{"SECRET":"super-secret-value"}"#);
    std::os::unix::fs::symlink(&outside, root.join("env.json")).unwrap();
    script(
        &root,
        "preflight.sh",
        &format!("printf '%s\\n' '{VALID_JSON}'"),
    );
    let config = make_config(&root, "preflight.sh", Some("env.json"));
    let error = run_preflight(&config, "alpha").unwrap_err();
    assert_eq!(error.code(), "path_escape");
}

#[test]
fn invalid_env_files_are_refused() {
    for (label, contents) in [
        ("bad-key", r#"{"1BAD":"x"}"#),
        ("non-string", r#"{"SECRET":123}"#),
    ] {
        let temp = TempDir::new(label);
        write_env(&temp.0, contents);
        script(
            &temp.0,
            "preflight.sh",
            &format!("printf '%s\\n' '{VALID_JSON}'"),
        );
        let config = make_config(&temp.0, "preflight.sh", Some("env.json"));
        let error = run_preflight(&config, "alpha").unwrap_err();
        assert_eq!(error.code(), "env_invalid", "{label}");
    }
}

#[test]
fn oversized_stdout_is_refused() {
    let temp = TempDir::new("stdout-limit");
    script(
        &temp.0,
        "preflight.sh",
        "dd if=/dev/zero bs=1024 count=257 2>/dev/null | tr '\\0' 'x'",
    );
    let config = make_config(&temp.0, "preflight.sh", None);
    let error = run_preflight(&config, "alpha").unwrap_err();
    assert_eq!(error.code(), "preflight_output_limit");
}

#[test]
fn preflight_report_is_a_closed_schema_and_round_trips() {
    let value: Value = serde_json::from_str(VALID_JSON).unwrap();
    let report: PreflightReport = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(&report).unwrap(), value);

    let mut extra = value;
    extra["unexpected"] = json!(true);
    assert!(serde_json::from_value::<PreflightReport>(extra).is_err());
}

#[test]
fn cli_preflight_failure_preserves_the_typed_report() {
    let temp = TempDir::new("cli-failure");
    let root = temp.0.join("root");
    fs::create_dir_all(&root).unwrap();
    script(
        &root,
        "preflight.sh",
        &format!("printf '%s\\n' '{FAILING_JSON}'\nexit 2"),
    );
    let config = write_projects_config(&temp.0, &root, "preflight.sh", None);
    let output = run_cli(&config, &["--json", "preflight", "--project", "alpha"]);
    assert_eq!(output.status.code(), Some(1));
    let value = stdout_json(&output);
    assert_eq!(value["ok"], json!(false));
    assert_eq!(value["kind"], json!("preflight"));
    assert_eq!(value["code"], json!("preflight_failed"));
    assert_eq!(value["data"]["checks"][0]["id"], json!("toolchain"));
    assert_eq!(
        value["data"]["checks"][0]["next_action"],
        json!("install rust-toolchain")
    );
    assert_eq!(value["data"]["ok"], json!(false));
}

#[test]
fn cli_preflight_unknown_preserves_the_typed_report() {
    let temp = TempDir::new("cli-unknown");
    let root = temp.0.join("root");
    fs::create_dir_all(&root).unwrap();
    script(
        &root,
        "preflight.sh",
        &format!("printf '%s\\n' '{UNKNOWN_JSON}'\nexit 3"),
    );
    let config = write_projects_config(&temp.0, &root, "preflight.sh", None);
    let output = run_cli(&config, &["--json", "preflight", "--project", "alpha"]);
    assert_eq!(output.status.code(), Some(1));
    let value = stdout_json(&output);
    assert_eq!(value["ok"], json!(false));
    assert_eq!(value["kind"], json!("preflight"));
    assert_eq!(value["code"], json!("preflight_unknown"));
    assert_eq!(value["data"]["checks"][0]["status"], json!("unknown"));
}

#[test]
fn cli_preflight_failure_never_echoes_script_output_or_env_values() {
    let temp = TempDir::new("cli-secret");
    let root = temp.0.join("root");
    fs::create_dir_all(&root).unwrap();
    write_env(&root, r#"{"SECRET":"super-secret-value"}"#);
    script(
        &root,
        "preflight.sh",
        &format!("printf '%s\\n' \"$SECRET\" >&2\nprintf '%s\\n' '{FAILING_JSON}'\nexit 2"),
    );
    let config = write_projects_config(&temp.0, &root, "preflight.sh", Some("env.json"));
    let output = run_cli(&config, &["--json", "preflight", "--project", "alpha"]);
    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stdout.contains("super-secret-value"), "{stdout}");
    assert!(!stderr.contains("super-secret-value"), "{stderr}");
    // Raw child output is never echoed on stderr, only validated report fields.
    assert!(!stderr.contains("rustc is missing"), "{stderr}");
    assert_eq!(stdout_json(&output)["code"], json!("preflight_failed"));
}

#[test]
fn cli_preflight_pass_uses_the_ok_envelope() {
    let temp = TempDir::new("cli-pass");
    let root = temp.0.join("root");
    fs::create_dir_all(&root).unwrap();
    script(
        &root,
        "preflight.sh",
        &format!("printf '%s\\n' '{VALID_JSON}'"),
    );
    let config = write_projects_config(&temp.0, &root, "preflight.sh", None);
    let output = run_cli(&config, &["--json", "preflight", "--project", "alpha"]);
    assert_eq!(output.status.code(), Some(0));
    let value = stdout_json(&output);
    assert_eq!(value["ok"], json!(true));
    assert_eq!(value["kind"], json!("preflight"));
    assert_eq!(value["data"]["checks"][0]["id"], json!("toolchain"));
}

#[test]
fn non_utf8_arguments_are_refused_without_panicking() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let _guard = fork_guard();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_kiln"))
        .arg(OsStr::from_bytes(b"\xff"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let value = stdout_json(&output);
    assert_eq!(value["ok"], json!(false));
    assert_eq!(value["code"], json!("usage"));
}

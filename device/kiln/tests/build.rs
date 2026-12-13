#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use summrise_kiln::build::{start_build, JobStatus};
use summrise_kiln::logs::LogPage;
use summrise_kiln::{cancel_job, job_logs, job_status, JobState, JobStore, WorkConfig};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "kiln-build-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&path);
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

fn write_owner_file(path: &Path, contents: &str) {
    fs::write(path, contents).unwrap();
    set_mode(path, 0o600);
}

fn script(root: &Path, name: &str, body: &str) {
    let path = root.join(name);
    // Staged and renamed for the reason tests/preflight.rs records: a fork on
    // another test thread can inherit this file's write descriptor and make
    // the exec of it fail ETXTBSY.
    let staged = root.join(format!(".{name}.staged"));
    fs::write(&staged, format!("#!/bin/sh\n{body}\n")).unwrap();
    set_mode(&staged, 0o755);
    fs::rename(&staged, &path).unwrap();
}

const PREFLIGHT_OK: &str = r#"{"ok":true,"checks":[{"id":"toolchain","status":"pass","message":"make found","next_action":null}],"drift":{"status":"clean","summary":"repository matches anchors"}}"#;
const PREFLIGHT_FAIL: &str = r#"{"ok":false,"checks":[{"id":"toolchain","status":"fail","message":"rustc missing","next_action":"install toolchain"}],"drift":{"status":"clean","summary":"repository matches anchors"}}"#;
const PREFLIGHT_FAIL_EXIT: i32 = 2;
const PREFLIGHT_OK_EXIT: i32 = 0;

fn build_script_body(event: &str, extra: &str, code: i32) -> String {
    format!(
        r#"printf '%s\n' '{{"event":"started"}}'
printf '%s\n' '{{"event":"progress","summary":"step one"}}'
printf '%s\n' '{event}'
{extra}
exit {code}"#
    )
}

/// A self-contained fixture: work config, scripts, store, and CLI config file.
struct Fixture {
    _dir: TempDir,
    root: PathBuf,
    store: JobStore,
    config: WorkConfig,
    config_path: PathBuf,
}

impl Fixture {
    fn new(label: &str, preflight: &str, build_body: &str) -> Self {
        Self::build(label, preflight, build_body, None)
    }

    /// A fixture whose project has an owner-only `env.json` for I4 redaction.
    fn with_env(label: &str, preflight: &str, build_body: &str, env_json: &str) -> Self {
        Self::build(label, preflight, build_body, Some(env_json))
    }

    fn build(label: &str, preflight: &str, build_body: &str, env_json: Option<&str>) -> Self {
        let dir = TempDir::new(label);
        let root = dir.0.join("project");
        fs::create_dir_all(&root).unwrap();
        let env_file = if let Some(env_json) = env_json {
            write_owner_file(&root.join("env.json"), env_json);
            Some("env.json")
        } else {
            None
        };
        let exit = if preflight == PREFLIGHT_FAIL {
            PREFLIGHT_FAIL_EXIT
        } else {
            PREFLIGHT_OK_EXIT
        };
        script(
            &root,
            "preflight.sh",
            &format!("printf '%s\\n' '{preflight}'\nexit {exit}"),
        );
        // Library-level start_build launches the real kiln binary as the
        // detached supervisor; a cargo integration-test harness cannot serve
        // that role. All tests use the same override value.
        std::env::set_var("KILN_SUPERVISOR_BIN", env!("CARGO_BIN_EXE_kiln"));
        script(&root, "build.sh", build_body);
        let config = WorkConfig::from_value(json!({
            "version": 1,
            "projects": {
                "alpha": {
                    "root": root.display().to_string(),
                    "preflight_script": "preflight.sh",
                    "build_script": "build.sh",
                    "package_mode": false,
                    "allowed_packages": [],
                    "artifact_globs": ["out/*.bin"],
                    "env_file": env_file,
                    "allow_empty_artifacts": true
                }
            }
        }))
        .unwrap();
        let config_path = dir.0.join("projects.json");
        write_owner_file(&config_path, &serde_json::to_string(&config).unwrap());
        let store = JobStore::open(dir.0.join("state")).unwrap();
        Self {
            _dir: dir,
            root,
            store,
            config,
            config_path,
        }
    }

    /// Overrides the artifact globs of the default fixture for deep-path tests.
    /// The supervisor receives the config through the request descriptor.
    fn with_globs(mut self, globs: &[&str]) -> Self {
        let project = self.config.projects.get_mut("alpha").unwrap();
        project.artifact_globs = globs.iter().map(|value| (*value).to_owned()).collect();
        self
    }

    fn start(&self, request: &str) -> summrise_kiln::JobRecord {
        start_build(&self.store, &self.config, "alpha", None, None, request).unwrap()
    }
}

/// A detached supervisor is never waited on by its launcher, so it may linger
/// as a zombie. Cancellation is complete once no non-zombie process remains
/// in its group.
fn group_gone(pid: u32) -> bool {
    let target = pid as i32;
    let Ok(entries) = fs::read_dir("/proc") else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let Ok(text) = fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let Some((_, rest)) = text.rsplit_once(')') else {
            continue;
        };
        let mut fields = rest.split_whitespace();
        let Some(state) = fields.next() else { continue };
        let Some(pgrp) = fields.nth(1).and_then(|value| value.parse::<i32>().ok()) else {
            continue;
        };
        if pgrp == target && state != "Z" {
            return false;
        }
    }
    true
}

fn wait_for<F: Fn() -> bool>(deadline: Duration, predicate: F) -> bool {
    let started = Instant::now();
    while started.elapsed() < deadline {
        if predicate() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    predicate()
}

/// Runs the real CLI with a fixture's owner-only config and state root.
fn run_cli(fixture: &Fixture, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kiln"))
        .env("KILN_CONFIG", &fixture.config_path)
        .env("KILN_STATE", &fixture.store.root)
        .args(args)
        .output()
        .unwrap()
}

const FINISH_EVENT: &str = r#"{"event":"finished","ok":true,"summary":"build completed"}"#;

/// Guards the guarantee that a started job is durable and its detached process
/// is actually live before `build.start` returns.
#[test]
fn start_returns_only_after_durable_running_record() {
    let fixture = Fixture::new(
        "durable",
        PREFLIGHT_OK,
        &build_script_body(FINISH_EVENT, "sleep 2", 0),
    );
    let record = fixture.start("req-durable");
    assert_eq!(
        record.state,
        JobState::Running,
        "actual durable state is reported"
    );
    let pid = record.pid.expect("running record carries supervisor pid");
    let live = std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .expect("supervisor is live when start returns");
    assert!(live.contains("kiln"), "supervisor process is our binary");
    let stored = fixture.store.get(&record.job_id).unwrap().unwrap();
    assert_eq!(stored.state, JobState::Running);
    assert_eq!(stored.pid, Some(pid));
    // The detached supervisor leads its own process group.
    let pgid = live
        .split_whitespace()
        .nth(4)
        .unwrap()
        .parse::<i32>()
        .unwrap();
    assert_eq!(pgid, pid as i32, "supervisor leads a new process group");
}

/// Guards the gate that a failing preflight must create no job at all.
#[test]
fn preflight_failure_creates_no_job() {
    let fixture = Fixture::new(
        "preflight-gate",
        PREFLIGHT_FAIL,
        &build_script_body(FINISH_EVENT, "", 0),
    );
    let error = start_build(
        &fixture.store,
        &fixture.config,
        "alpha",
        None,
        None,
        "req-no-job",
    )
    .unwrap_err();
    assert_eq!(error.code(), "preflight_failed");
    assert!(
        fixture
            .store
            .get_by_request("req-no-job")
            .unwrap()
            .is_none(),
        "no durable job exists after preflight failure"
    );
}

/// Guards that exit 0 plus a valid final event yields Succeeded.
#[test]
fn valid_finished_event_and_zero_exit_succeeds() {
    let fixture = Fixture::new(
        "success",
        PREFLIGHT_OK,
        &build_script_body(FINISH_EVENT, "", 0),
    );
    let record = fixture.start("req-success");
    assert!(wait_for(Duration::from_secs(10), || {
        matches!(
            fixture.store.get(&record.job_id).unwrap().unwrap().state,
            JobState::Succeeded
        )
    }));
    let final_record = fixture.store.get(&record.job_id).unwrap().unwrap();
    assert_eq!(final_record.exit_code, Some(0));
    assert_eq!(final_record.summary.as_deref(), Some("build completed"));
}

/// A deep but legal (<512-byte total) artifact path must survive a real build
/// and be listed by the real CLI — the read guard must not over-reject it.
#[test]
fn deep_legal_artifact_path_lists_after_real_build() {
    // 4 + (30*15 + 29) + 9 = 492 bytes total, under the 512-byte read bound.
    let segments: Vec<String> = (0..30)
        .map(|index| format!("d{index:02}{}", "x".repeat(11)))
        .collect();
    let nested = segments.join("/");
    let extra = format!("mkdir -p 'out/{nested}'\nprintf 'deep' > 'out/{nested}/deep.bin'");
    let fixture = Fixture::new(
        "deep-legal",
        PREFLIGHT_OK,
        &build_script_body(FINISH_EVENT, &extra, 0),
    )
    .with_globs(&["out/**/*.bin"]);
    let record = fixture.start("req-deep-legal");
    assert!(
        wait_for(Duration::from_secs(15), || {
            matches!(
                fixture.store.get(&record.job_id).unwrap().unwrap().state,
                JobState::Succeeded
            )
        }),
        "a deep-but-legal artifact path must still succeed"
    );

    let output = run_cli(
        &fixture,
        &["--json", "artifacts", "list", "--job", &record.job_id],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["ok"], true);
    assert_eq!(value["kind"], "artifacts");
    assert_eq!(value["data"]["total"], 1);
    assert_eq!(
        value["data"]["items"][0]["relative_path"],
        format!("out/{nested}/deep.bin")
    );
    assert_eq!(value["data"]["items"][0]["len"], 4);
    assert_eq!(
        value["data"]["items"][0]["sha256"].as_str().unwrap().len(),
        64
    );
}

/// Guards that a build with a valid final event and a summary larger than the
/// store's 1024-byte cap is truncated to the cap and still reported Succeeded.
#[test]
fn long_finished_summary_is_truncated_and_succeeds() {
    let long_summary = "s".repeat(2048);
    let finish_event =
        format!("{{\"event\":\"finished\",\"ok\":true,\"summary\":\"{long_summary}\"}}");
    let fixture = Fixture::new(
        "long-summary",
        PREFLIGHT_OK,
        &build_script_body(&finish_event, "", 0),
    );
    let record = fixture.start("req-long-summary");
    assert!(wait_for(Duration::from_secs(10), || {
        matches!(
            fixture.store.get(&record.job_id).unwrap().unwrap().state,
            JobState::Succeeded
        )
    }));
    let final_record = fixture.store.get(&record.job_id).unwrap().unwrap();
    assert_eq!(final_record.exit_code, Some(0));
    assert_eq!(final_record.summary.as_ref().map(String::len), Some(1024));
}

/// Guards that a nonzero exit, even with a finished event, is never Succeeded.
#[test]
fn nonzero_exit_fails_despite_finished_event() {
    let fixture = Fixture::new(
        "nonzero",
        PREFLIGHT_OK,
        &build_script_body(FINISH_EVENT, "", 7),
    );
    let record = fixture.start("req-nonzero");
    assert!(wait_for(Duration::from_secs(10), || {
        fixture
            .store
            .get(&record.job_id)
            .unwrap()
            .unwrap()
            .state
            .is_terminal()
    }));
    let final_record = fixture.store.get(&record.job_id).unwrap().unwrap();
    assert_eq!(final_record.state, JobState::Failed);
    assert_eq!(final_record.exit_code, Some(7));
}

/// Guards that success is refused when the final event is missing.
#[test]
fn missing_finished_event_fails() {
    let fixture = Fixture::new(
        "no-final",
        PREFLIGHT_OK,
        &build_script_body(r#"{"event":"progress","summary":"only progress"}"#, "", 0),
    );
    let record = fixture.start("req-no-final");
    assert!(wait_for(Duration::from_secs(10), || {
        fixture
            .store
            .get(&record.job_id)
            .unwrap()
            .unwrap()
            .state
            .is_terminal()
    }));
    assert_eq!(
        fixture.store.get(&record.job_id).unwrap().unwrap().state,
        JobState::Failed
    );
}

/// Guards cursor stability and the 256 KiB hard cap on log reads.
#[test]
fn log_cursor_is_stable_and_reads_are_capped() {
    let fixture = Fixture::new(
        "logs-cap",
        PREFLIGHT_OK,
        &build_script_body(FINISH_EVENT, "", 0),
    );
    let record = fixture.start("req-logs-cap");
    assert!(wait_for(Duration::from_secs(10), || {
        fixture
            .store
            .get(&record.job_id)
            .unwrap()
            .unwrap()
            .state
            .is_terminal()
    }));
    let directory = fixture.store.root.join("jobs").join(&record.job_id);
    // Write 300 KiB of complete 1 KiB lines.
    let line = format!("{}\n", "x".repeat(1023));
    let mut contents = String::new();
    for _ in 0..300 {
        contents.push_str(&line);
    }
    fs::write(directory.join("build.log"), contents).unwrap();

    let first = job_logs(&fixture.store, &record.job_id, None, Some(64 * 1024)).unwrap();
    assert!(first.rows.iter().map(String::len).sum::<usize>() <= 64 * 1024);
    assert!(first.truncated);
    let capped = job_logs(&fixture.store, &record.job_id, None, Some(1024 * 1024)).unwrap();
    assert!(capped.rows.iter().map(String::len).sum::<usize>() <= 256 * 1024);
    let mut expected_cursor = first.next_cursor;
    let mut seen = first.rows.len();
    let mut second = job_logs(
        &fixture.store,
        &record.job_id,
        Some(first.next_cursor),
        None,
    )
    .unwrap();
    // A default 64 KiB page may need several reads to drain 300 KiB.
    while !second.rows.is_empty() {
        expected_cursor = second.next_cursor;
        seen += second.rows.len();
        if expected_cursor >= 300 * 1024 {
            break;
        }
        second = job_logs(&fixture.store, &record.job_id, Some(expected_cursor), None).unwrap();
    }
    assert_eq!(
        expected_cursor,
        300 * 1024,
        "cursor advances by consumed bytes"
    );
    assert_eq!(seen, 300, "every complete line is returned exactly once");
    let reread = job_logs(&fixture.store, &record.job_id, None, Some(64 * 1024)).unwrap();
    assert_eq!(
        reread.next_cursor, first.next_cursor,
        "unchanged file gives stable cursor"
    );
    assert_eq!(reread.rows, first.rows);
}

/// Guards that credential-shaped text never escapes through logs.
#[test]
fn secrets_are_redacted_in_stored_log_and_api() {
    // The supervisor redacts at write time: have the build script itself emit
    // credential-shaped text so the stored log is exercised, not a test that
    // writes straight into the file.
    let extra = "printf '%s\\n' 'Authorization: Bearer abcdef0123456789' >&2\nprintf '%s\\n' 'API_TOKEN=supersecretvalue' >&2\nprintf '%s\\n' '-----BEGIN PRIVATE KEY-----' >&2";
    let fixture = Fixture::new(
        "redaction-write",
        PREFLIGHT_OK,
        &build_script_body(FINISH_EVENT, extra, 0),
    );
    let record = fixture.start("req-redaction-write");
    assert!(wait_for(Duration::from_secs(10), || {
        fixture
            .store
            .get(&record.job_id)
            .unwrap()
            .unwrap()
            .state
            .is_terminal()
    }));
    let directory = fixture.store.root.join("jobs").join(&record.job_id);
    let raw = fs::read_to_string(directory.join("build.log")).unwrap();
    assert!(
        !raw.contains("abcdef0123456789"),
        "stored log is redacted at write time"
    );
    assert!(
        !raw.contains("supersecretvalue"),
        "stored log is redacted at write time"
    );
    let page = job_logs(&fixture.store, &record.job_id, None, None).unwrap();
    let joined = page.rows.join("\n");
    assert!(!joined.contains("abcdef0123456789"));
    assert!(!joined.contains("supersecretvalue"));
    assert!(joined.contains("[REDACTED]"));
}

/// Guards cancellation semantics: signal the group, finish only after it is
/// gone, and remain idempotent afterwards.
#[test]
fn cancel_signals_group_and_is_idempotent() {
    let fixture = Fixture::new(
        "cancel",
        PREFLIGHT_OK,
        &build_script_body(FINISH_EVENT, "sleep 30", 0),
    );
    let record = fixture.start("req-cancel");
    let pid = record.pid.unwrap();
    let first = cancel_job(&fixture.store, &record.job_id).unwrap();
    assert_eq!(first.state, JobState::Cancelled);
    assert!(
        wait_for(Duration::from_secs(2), || group_gone(pid)),
        "process group is gone before cancel reports success"
    );
    let second = cancel_job(&fixture.store, &record.job_id).unwrap();
    assert_eq!(
        second.state,
        JobState::Cancelled,
        "repeat cancel is idempotent"
    );
}

/// Guards that a build script ignoring SIGTERM still ends Cancelled within the
/// bounded wait (the group is signalled, then killed).
#[test]
fn cancel_handles_script_ignoring_sigterm() {
    let fixture = Fixture::new(
        "cancel-stubborn",
        PREFLIGHT_OK,
        "#!/bin/sh\ntrap '' TERM\nprintf '%s\\n' '{\"event\":\"started\"}'\nsleep 30\n",
    );
    let record = fixture.start("req-stubborn");
    let cancelled = cancel_job(&fixture.store, &record.job_id).unwrap();
    assert_eq!(cancelled.state, JobState::Cancelled);
    let pid = cancelled.pid.unwrap();
    assert!(wait_for(Duration::from_secs(2), || group_gone(pid)));
}

/// Guards typed not-found behavior and an empty page for an existing job with
/// no log file yet.
#[test]
fn unknown_job_is_refused_and_missing_log_is_empty() {
    let fixture = Fixture::new(
        "missing",
        PREFLIGHT_OK,
        &build_script_body(FINISH_EVENT, "sleep 2", 0),
    );
    let unknown = "j00000000000000000000000000000000";
    assert_eq!(
        job_status(&fixture.store, unknown).unwrap_err().code(),
        "not_found"
    );
    assert_eq!(
        job_logs(&fixture.store, unknown, None, None)
            .unwrap_err()
            .code(),
        "not_found"
    );
    assert_eq!(
        cancel_job(&fixture.store, unknown).unwrap_err().code(),
        "not_found"
    );

    let record = fixture.start("req-missing-log");
    assert!(wait_for(Duration::from_secs(10), || {
        fixture
            .store
            .get(&record.job_id)
            .unwrap()
            .unwrap()
            .state
            .is_terminal()
    }));
    let log_path = fixture
        .store
        .root
        .join("jobs")
        .join(&record.job_id)
        .join("build.log");
    fs::remove_file(&log_path).unwrap();
    let page = job_logs(&fixture.store, &record.job_id, None, None).unwrap();
    let LogPage {
        rows,
        next_cursor,
        truncated,
        cap_reached,
    } = page;
    assert!(rows.is_empty());
    assert_eq!(next_cursor, 0);
    assert!(!truncated);
    assert!(!cap_reached);
}

/// Guards the binary protocol: one JSON envelope, safe data, and correct exit
/// codes for the four documented commands.
#[test]
fn binary_protocol_envelopes_are_safe_and_typed() {
    let fixture = Fixture::new(
        "binary",
        PREFLIGHT_OK,
        &build_script_body(FINISH_EVENT, "sleep 2", 0),
    );
    let run = |args: &[&str]| -> Output {
        Command::new(env!("CARGO_BIN_EXE_kiln"))
            .env("KILN_CONFIG", &fixture.config_path)
            .env("KILN_STATE", &fixture.store.root)
            .args(args)
            .output()
            .unwrap()
    };
    let decode = |output: &Output| -> Value {
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
            panic!(
                "stdout is not one JSON object: {}",
                String::from_utf8_lossy(&output.stdout)
            )
        })
    };

    let started = decode(&run(&[
        "--json",
        "build",
        "start",
        "--project",
        "alpha",
        "--request-id",
        "req-binary",
        "--jobs",
        "1",
    ]));
    assert_eq!(started["ok"], true);
    assert_eq!(started["kind"], "build_started");
    assert_eq!(started["data"]["state"], "running");
    let job_id = started["data"]["job_id"].as_str().unwrap().to_owned();
    let output_text = started.to_string();
    assert!(!output_text.contains(fixture.root.display().to_string().as_str()));
    assert!(!output_text.contains("preflight.sh"));

    let status = decode(&run(&["--json", "job", "status", "--job", &job_id]));
    assert_eq!(status["ok"], true);
    assert_eq!(status["kind"], "job_status");
    assert!(status["data"]["state"].is_string());

    let logs = decode(&run(&["--json", "job", "logs", "--job", &job_id]));
    assert_eq!(logs["ok"], true);
    assert!(logs["data"]["rows"].is_array());

    let cancelled = decode(&run(&["--json", "job", "cancel", "--job", &job_id]));
    assert_eq!(cancelled["ok"], true);
    assert_eq!(cancelled["data"]["state"], "cancelled");

    let missing = run(&[
        "--json",
        "job",
        "status",
        "--job",
        "j00000000000000000000000000000000",
    ]);
    assert_eq!(missing.status.code(), Some(1));
    let missing = decode(&missing);
    assert_eq!(missing["ok"], false);
    assert_eq!(missing["code"], "not_found");
}

/// Guards the supervisor's bounded wait for the launcher's durable
/// `set_running` record: a supervisor invoked directly on a job that stays
/// Queued must fail closed after the wait rather than hang forever.
#[test]
fn supervisor_times_out_waiting_for_running_record() {
    let dir = TempDir::new("supervise-timeout");
    let store = JobStore::open(dir.0.join("state")).unwrap();
    let record = store
        .create(
            "req-supervise-timeout",
            "alpha",
            &[
                "--project".to_owned(),
                "alpha".to_owned(),
                "--json".to_owned(),
            ],
        )
        .unwrap();
    assert_eq!(record.state, JobState::Queued);
    let output = Command::new(env!("CARGO_BIN_EXE_kiln"))
        .args(["--json", "job", "supervise", "--job", &record.job_id])
        .env("KILN_STATE", &store.root)
        // No KILN_CONFIG or descriptor: the timeout is checked before any
        // config/script work, so failure is deterministic and path-based.
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let final_record = store.get(&record.job_id).unwrap().unwrap();
    assert_eq!(final_record.state, JobState::Failed);
}

/// Guards that repeated start with the same request id never spawns a second
/// supervisor and returns the durable job unchanged.
#[test]
fn repeated_request_id_returns_existing_job() {
    let fixture = Fixture::new(
        "idempotent",
        PREFLIGHT_OK,
        &build_script_body(FINISH_EVENT, "sleep 2", 0),
    );
    let first = fixture.start("req-idempotent");
    let second = fixture.start("req-idempotent");
    assert_eq!(first.job_id, second.job_id);
    assert_eq!(second.state, JobState::Running);
    let pid = first.pid.unwrap();
    assert_eq!(second.pid, Some(pid), "the same running job is returned");
}

/// A lost-acknowledgement retry must return the durable job before running a
/// fresh preflight: a gate that has since begun failing must not hide the job
/// the first call already created, nor may the retry spawn a second build.
#[test]
fn retry_with_newly_failing_preflight_returns_the_durable_job() {
    let fixture = Fixture::new(
        "lost-ack",
        PREFLIGHT_OK,
        &build_script_body(FINISH_EVENT, "sleep 2", 0),
    );
    let first = fixture.start("req-lost-ack");
    script(
        &fixture.root,
        "preflight.sh",
        &format!("printf '%s\\n' '{PREFLIGHT_FAIL}'\nexit {PREFLIGHT_FAIL_EXIT}"),
    );
    let retry = fixture.start("req-lost-ack");
    assert_eq!(retry.job_id, first.job_id);
    assert_eq!(retry.request_id, first.request_id);
    assert_eq!(retry.state, JobState::Running);
    assert_eq!(retry.pid, first.pid, "no second supervisor was spawned");
}

/// Guards that the hidden supervisor writes no protocol envelope to stdout,
/// only an exit code.
#[test]
fn hidden_supervise_emits_no_protocol_json() {
    let dir = TempDir::new("no-json");
    let output = Command::new(env!("CARGO_BIN_EXE_kiln"))
        .args([
            "--json",
            "job",
            "supervise",
            "--job",
            "j00000000000000000000000000000000",
        ])
        .env("KILN_STATE", &dir.0)
        .output()
        .unwrap();
    assert!(
        output.stdout.is_empty(),
        "supervisor stdout is reserved for the build log"
    );
    assert_eq!(output.status.code(), Some(1));
}

/// Guards read-time redaction of token-shaped values and query parameters.
#[test]
fn read_time_redaction_covers_tokens_and_query_parameters() {
    let fixture = Fixture::new(
        "read-redaction",
        PREFLIGHT_OK,
        &build_script_body(FINISH_EVENT, "", 0),
    );
    let record = fixture.start("req-read-redaction");
    assert!(wait_for(Duration::from_secs(10), || {
        fixture
            .store
            .get(&record.job_id)
            .unwrap()
            .unwrap()
            .state
            .is_terminal()
    }));
    let directory = fixture.store.root.join("jobs").join(&record.job_id);
    fs::write(
        directory.join("build.log"),
        "https://host/path?token=abcdef0123456789abcdef0123456789\nrawtoken abcdef0123456789abcdef0123456789\n",
    )
    .unwrap();
    let page = job_logs(&fixture.store, &record.job_id, None, None).unwrap();
    let joined = page.rows.join("\n");
    assert!(!joined.contains("abcdef0123456789abcdef0123456789"));
    assert!(joined.contains("token=[REDACTED]"));
}

/// Guards that an unknown request id is rejected with a typed error before a
/// job can be created.
#[test]
fn invalid_request_id_is_refused_without_creating_job() {
    let fixture = Fixture::new(
        "bad-request",
        PREFLIGHT_OK,
        &build_script_body(FINISH_EVENT, "", 0),
    );
    let error = start_build(
        &fixture.store,
        &fixture.config,
        "alpha",
        None,
        None,
        "bad\nrequest",
    )
    .unwrap_err();
    assert_eq!(error.code(), "invalid_request");
}

/// Guards that job status never leaks host paths through its typed view.
#[test]
fn job_status_is_a_typed_view_without_host_paths() {
    let fixture = Fixture::new(
        "status-view",
        PREFLIGHT_OK,
        &build_script_body(FINISH_EVENT, "sleep 2", 0),
    );
    let record = fixture.start("req-status");
    let status: JobStatus = job_status(&fixture.store, &record.job_id).unwrap();
    let text = serde_json::to_string(&status).unwrap();
    assert!(!text.contains(fixture.root.display().to_string().as_str()));
    assert_eq!(status.job_id, record.job_id);
    assert_eq!(status.state, JobState::Running);
}

// --- Security I4: supervisor state/ownership gate -------------------------

const SENTINEL: &str = "gate-sentinel";

/// A build script that records a side effect, so a test can prove the script
/// never ran. The sentinel is relative to the project root (the supervisor
/// runs the script with `current_dir(root)`).
fn sentinel_build_body() -> String {
    format!(
        "printf 'ran\\n' > {SENTINEL}\n{}",
        build_script_body(FINISH_EVENT, "", 0)
    )
}

/// Write the private request descriptor the supervisor reconstructs from,
/// mirroring the launcher's on-disk format without spawning a supervisor.
fn write_descriptor(store: &JobStore, job_id: &str, project: &str, config: &WorkConfig) {
    let dir = store.root.join("jobs").join(job_id);
    fs::create_dir_all(&dir).unwrap();
    let descriptor = json!({
        "job_id": job_id,
        "project": project,
        "arguments": ["--project", project, "--json"],
        "config": config,
    });
    fs::write(
        dir.join("request.json"),
        serde_json::to_vec(&descriptor).unwrap(),
    )
    .unwrap();
}

fn gate_record(state: JobState, pid: Option<u32>) -> summrise_kiln::JobRecord {
    summrise_kiln::JobRecord {
        job_id: "j00000000000000000000000000000000".to_owned(),
        request_id: "req-gate".to_owned(),
        project: "alpha".to_owned(),
        normalized_args_hash: "hash".to_owned(),
        state,
        created_at: 0,
        started_at: None,
        finished_at: None,
        exit_code: None,
        summary: None,
        pid,
        pid_start_ticks: None,
    }
}

/// The predicate is fail-closed: only a Running record owned by this very
/// process passes. Without this, every existing spawn->Running->finish test
/// would also prove acceptance; this pins the exact boundary directly.
#[cfg(unix)]
#[test]
fn supervisor_may_execute_gate_is_fail_closed() {
    use summrise_kiln::build::supervisor_may_execute;
    let own = Some(std::process::id());
    assert!(!supervisor_may_execute(&gate_record(JobState::Queued, own)));
    for terminal in [
        JobState::Succeeded,
        JobState::Failed,
        JobState::Cancelled,
        JobState::Unknown,
    ] {
        assert!(!supervisor_may_execute(&gate_record(terminal, own)));
    }
    assert!(!supervisor_may_execute(&gate_record(
        JobState::Running,
        None
    )));
    assert!(!supervisor_may_execute(&gate_record(
        JobState::Running,
        Some(std::process::id().wrapping_add(1))
    )));
    assert!(supervisor_may_execute(&gate_record(JobState::Running, own)));
}

/// B1: a record finished Cancelled while still Queued must never reach its
/// build script. With a valid descriptor present, the sentinel proves the
/// refusal is the gate and not a missing descriptor.
#[test]
fn supervisor_refuses_cancelled_record_without_running_script() {
    let fixture = Fixture::new("gate-cancelled", PREFLIGHT_OK, &sentinel_build_body());
    let record = fixture
        .store
        .create(
            "req-gate-cancelled",
            "alpha",
            &[
                "--project".to_owned(),
                "alpha".to_owned(),
                "--json".to_owned(),
            ],
        )
        .unwrap();
    assert_eq!(record.state, JobState::Queued);
    fixture
        .store
        .finish(&record.job_id, JobState::Cancelled, None, None)
        .unwrap();
    write_descriptor(&fixture.store, &record.job_id, "alpha", &fixture.config);

    let output = Command::new(env!("CARGO_BIN_EXE_kiln"))
        .args(["--json", "job", "supervise", "--job", &record.job_id])
        .env("KILN_STATE", &fixture.store.root)
        .output()
        .unwrap();
    assert_ne!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty(), "no protocol output on refusal");
    assert!(
        !fixture.root.join(SENTINEL).exists(),
        "a cancelled job must not run its build script"
    );
}

/// B1 (unix): a Running record whose pid belongs to another live process
/// (here the test harness, not the spawned supervisor) is refused the same
/// way, with no script side effect and no stdout.
#[cfg(unix)]
#[test]
fn supervisor_refuses_running_record_owned_by_another_pid() {
    let fixture = Fixture::new("gate-foreign-pid", PREFLIGHT_OK, &sentinel_build_body());
    let record = fixture
        .store
        .create(
            "req-gate-foreign-pid",
            "alpha",
            &[
                "--project".to_owned(),
                "alpha".to_owned(),
                "--json".to_owned(),
            ],
        )
        .unwrap();
    let running = fixture
        .store
        .set_running(&record.job_id, std::process::id(), None)
        .unwrap();
    assert_eq!(running.pid, Some(std::process::id()));
    write_descriptor(&fixture.store, &record.job_id, "alpha", &fixture.config);

    let output = Command::new(env!("CARGO_BIN_EXE_kiln"))
        .args(["--json", "job", "supervise", "--job", &record.job_id])
        .env("KILN_STATE", &fixture.store.root)
        .output()
        .unwrap();
    assert_ne!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty(), "no protocol output on refusal");
    assert!(
        !fixture.root.join(SENTINEL).exists(),
        "a foreign-pid job must not run its build script"
    );
}

/// B1 (unix): the gate is not always-false. Supervising in-process makes
/// `std::process::id()` exactly the recorded owner, so the script must still
/// run and the sentinel must appear.
#[cfg(unix)]
#[test]
fn supervisor_accepts_running_record_owned_by_this_process() {
    let fixture = Fixture::new("gate-own-pid", PREFLIGHT_OK, &sentinel_build_body());
    let record = fixture
        .store
        .create(
            "req-gate-own-pid",
            "alpha",
            &[
                "--project".to_owned(),
                "alpha".to_owned(),
                "--json".to_owned(),
            ],
        )
        .unwrap();
    fixture
        .store
        .set_running(&record.job_id, std::process::id(), None)
        .unwrap();
    write_descriptor(&fixture.store, &record.job_id, "alpha", &fixture.config);

    assert_eq!(
        summrise_kiln::build::supervise(&fixture.store, &record.job_id),
        0
    );
    assert!(
        fixture.root.join(SENTINEL).exists(),
        "an owned running job must still execute its build script"
    );
}

/// I4: a short configured env value must be redacted by the real `job logs`
/// CLI, not merely by the token/PEM patterns at write time.
#[test]
fn configured_short_secret_is_redacted_in_real_job_logs() {
    let body = r#"printf '%s\n' '{"event":"started"}'
printf '%s\n' "secret is $SHORT_SECRET"
printf '%s\n' '{"event":"finished","ok":true,"summary":"done"}'
exit 0"#;
    let fixture = Fixture::with_env(
        "secret-logs",
        PREFLIGHT_OK,
        body,
        r#"{"SHORT_SECRET":"s3cr3t"}"#,
    );
    let record = fixture.start("req-secret-logs");
    assert!(wait_for(Duration::from_secs(10), || {
        fixture
            .store
            .get(&record.job_id)
            .unwrap()
            .unwrap()
            .state
            .is_terminal()
    }));
    let stdout = String::from_utf8_lossy(
        &run_cli(
            &fixture,
            &["--json", "job", "logs", "--job", &record.job_id],
        )
        .stdout,
    )
    .into_owned();
    assert!(
        stdout.contains("[REDACTED]"),
        "configured value is replaced on the CLI boundary: {stdout}"
    );
    assert!(
        !stdout.contains("s3cr3t"),
        "raw secret never reaches CLI stdout: {stdout}"
    );
}

/// I4: the same value-aware redaction must cover `preflight` envelope strings.
#[test]
fn configured_short_secret_is_redacted_in_real_preflight() {
    let preflight = r#"{"ok":true,"checks":[{"id":"toolchain","status":"pass","message":"secret is s3cr3t","next_action":null}],"drift":{"status":"clean","summary":"repository matches anchors"}}"#;
    let fixture = Fixture::with_env(
        "secret-preflight",
        preflight,
        &build_script_body(FINISH_EVENT, "", 0),
        r#"{"SHORT_SECRET":"s3cr3t"}"#,
    );
    let stdout = String::from_utf8_lossy(
        &run_cli(&fixture, &["--json", "preflight", "--project", "alpha"]).stdout,
    )
    .into_owned();
    assert!(
        stdout.contains("[REDACTED]"),
        "configured value is replaced in the report: {stdout}"
    );
    assert!(
        !stdout.contains("s3cr3t"),
        "raw secret never reaches preflight stdout: {stdout}"
    );
}

/// sec-I5: a log far larger than 8 MiB stays bounded, emits one typed marker,
/// and reports `cap_reached` on every page while the job still succeeds.
#[test]
fn build_log_is_bounded_and_reports_cap_reached() {
    let long_line = "x".repeat(100);
    let body = format!(
        "yes {long_line} | head -n 85000\nprintf '%s\\n' '{{\"event\":\"finished\",\"ok\":true,\"summary\":\"done\"}}'\nexit 0"
    );
    let fixture = Fixture::new("log-cap-bounded", PREFLIGHT_OK, &body);
    let record = fixture.start("req-log-cap-bounded");
    assert!(
        wait_for(Duration::from_secs(120), || {
            fixture
                .store
                .get(&record.job_id)
                .unwrap()
                .unwrap()
                .state
                .is_terminal()
        }),
        "capped build still reaches a terminal state"
    );
    let state = fixture.store.get(&record.job_id).unwrap().unwrap().state;
    assert_eq!(
        state,
        JobState::Succeeded,
        "capped log does not fail the job"
    );
    let directory = fixture.store.root.join("jobs").join(&record.job_id);
    let bytes = fs::read(directory.join("build.log")).unwrap();
    assert!(bytes.len() <= 8 * 1024 * 1024, "log file is bounded");
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(
        text.matches("\"event\":\"log_truncated\"").count(),
        1,
        "exactly one typed marker is present"
    );
    assert!(
        directory.join("log.truncated").exists(),
        "sidecar marks the log as capped"
    );
    let stdout = String::from_utf8_lossy(
        &run_cli(
            &fixture,
            &["--json", "job", "logs", "--job", &record.job_id],
        )
        .stdout,
    )
    .into_owned();
    let envelope: Value =
        serde_json::from_str(&stdout).unwrap_or_else(|_| panic!("invalid CLI output: {stdout}"));
    assert_eq!(
        envelope["data"]["cap_reached"], true,
        "first page reports cap_reached: {stdout}"
    );
}

/// A short configured secret inside the `finished` event's summary is stored
/// verbatim (1 KiB bounded) and must be redacted when `job status` reads it.
#[test]
fn configured_short_secret_is_redacted_in_real_job_status() {
    let body = r#"printf '%s\n' '{"event":"started"}'
printf '%s\n' '{"event":"finished","ok":true,"summary":"secret s3cr3t here"}'
exit 0"#;
    let fixture = Fixture::with_env(
        "secret-status",
        PREFLIGHT_OK,
        body,
        r#"{"SHORT_SECRET":"s3cr3t"}"#,
    );
    let record = fixture.start("req-secret-status");
    assert!(wait_for(Duration::from_secs(10), || {
        fixture
            .store
            .get(&record.job_id)
            .unwrap()
            .unwrap()
            .state
            .is_terminal()
    }));
    let stdout = String::from_utf8_lossy(
        &run_cli(
            &fixture,
            &["--json", "job", "status", "--job", &record.job_id],
        )
        .stdout,
    )
    .into_owned();
    assert!(
        stdout.contains("[REDACTED]"),
        "summary secret is redacted on the status read: {stdout}"
    );
    assert!(
        !stdout.contains("s3cr3t"),
        "raw secret never reaches job status stdout: {stdout}"
    );
}

/// The same summary leaks through the terminal `cancel` early return and the
/// idempotent `build.start` retry; both must redact at their read boundary.
#[test]
fn configured_short_secret_is_redacted_in_real_cancel_and_retry() {
    let body = r#"printf '%s\n' '{"event":"started"}'
printf '%s\n' '{"event":"finished","ok":true,"summary":"secret s3cr3t here"}'
exit 0"#;
    let fixture = Fixture::with_env(
        "secret-retry",
        PREFLIGHT_OK,
        body,
        r#"{"SHORT_SECRET":"s3cr3t"}"#,
    );
    let record = fixture.start("req-secret-retry");
    assert!(wait_for(Duration::from_secs(10), || {
        fixture
            .store
            .get(&record.job_id)
            .unwrap()
            .unwrap()
            .state
            .is_terminal()
    }));

    let cancelled = String::from_utf8_lossy(
        &run_cli(
            &fixture,
            &["--json", "job", "cancel", "--job", &record.job_id],
        )
        .stdout,
    )
    .into_owned();
    assert!(
        cancelled.contains("[REDACTED]") && !cancelled.contains("s3cr3t"),
        "cancel's returned summary is redacted: {cancelled}"
    );

    let retry = String::from_utf8_lossy(
        &run_cli(
            &fixture,
            &[
                "--json",
                "build",
                "start",
                "--project",
                "alpha",
                "--request-id",
                "req-secret-retry",
            ],
        )
        .stdout,
    )
    .into_owned();
    assert!(
        retry.contains("[REDACTED]") && !retry.contains("s3cr3t"),
        "build.start retry's returned summary is redacted: {retry}"
    );
}

/// Contract R8's `find_request` early return is the first `start_build` exit
/// on a lost-acknowledgement retry. Both calls go through the real CLI so the
/// normalized arguments match and that exact path is exercised.
#[test]
fn find_request_retry_carries_redacted_summary() {
    let body = r#"printf '%s\n' '{"event":"started"}'
printf '%s\n' '{"event":"finished","ok":true,"summary":"secret s3cr3t here"}'
exit 0"#;
    let fixture = Fixture::with_env(
        "secret-find-request",
        PREFLIGHT_OK,
        body,
        r#"{"SHORT_SECRET":"s3cr3t"}"#,
    );
    let args = [
        "--json",
        "build",
        "start",
        "--project",
        "alpha",
        "--request-id",
        "req-find-request",
    ];
    let first = String::from_utf8_lossy(&run_cli(&fixture, &args).stdout).into_owned();
    let first: Value =
        serde_json::from_str(&first).unwrap_or_else(|_| panic!("bad start: {first}"));
    let job_id = first["data"]["job_id"].as_str().unwrap().to_owned();
    assert!(wait_for(Duration::from_secs(10), || {
        fixture
            .store
            .get(&job_id)
            .unwrap()
            .unwrap()
            .state
            .is_terminal()
    }));

    let retry = String::from_utf8_lossy(&run_cli(&fixture, &args).stdout).into_owned();
    let envelope: Value =
        serde_json::from_str(&retry).unwrap_or_else(|_| panic!("bad retry: {retry}"));
    assert!(
        !retry.contains("s3cr3t"),
        "no raw secret in the find_request retry envelope: {retry}"
    );
    assert_eq!(envelope["data"]["summary"], "secret [REDACTED] here");
}

/// The at-rest residual: a short configured secret must become `[REDACTED]` in
/// the raw owner-only `build.log` itself, not only on the CLI/MCP read path.
/// The 4 KiB per-line cut, the 8 MiB cap marker and its sidecar stay unchanged.
/// Assertion messages deliberately never print log content.
#[test]
fn a_configured_secret_never_reaches_the_raw_build_log() {
    // The first long line carries the secret; the fill lines drive the log to
    // its cap so the marker and sidecar are exercised in the same build.
    let body = format!(
        "printf '%s\\n' '{{\"event\":\"started\"}}'\n\
         printf '%s\\n' \"secret is $SHORT_SECRET {}\"\n\
         yes {} | head -n 2100\n\
         printf '%s\\n' '{{\"event\":\"finished\",\"ok\":true,\"summary\":\"done\"}}'\n\
         exit 0",
        "z".repeat(5000),
        "q".repeat(4095),
    );
    let fixture = Fixture::with_env(
        "raw-log-redaction",
        PREFLIGHT_OK,
        &body,
        r#"{"SHORT_SECRET":"s3cr3t"}"#,
    );
    let record = fixture.start("req-raw-log-redaction");
    assert!(wait_for(Duration::from_secs(120), || {
        fixture
            .store
            .get(&record.job_id)
            .unwrap()
            .unwrap()
            .state
            .is_terminal()
    }));
    let directory = fixture.store.root.join("jobs").join(&record.job_id);
    let bytes = fs::read(directory.join("build.log")).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(
        !text.contains("s3cr3t"),
        "a configured secret must never reach the raw build.log"
    );
    assert!(
        text.contains("[REDACTED]"),
        "the raw build.log carries the value-redaction marker"
    );
    let lines: Vec<&[u8]> = bytes.split(|byte| *byte == b'\n').collect();
    assert!(
        lines.iter().all(|line| line.len() <= 4096),
        "the 4 KiB per-line cut is unchanged"
    );
    assert!(
        lines.iter().any(|line| line.len() == 4096),
        "a 5000-byte line is cut to exactly 4 KiB"
    );
    assert_eq!(
        text.matches("\"event\":\"log_truncated\"").count(),
        1,
        "exactly one cap marker is written"
    );
    assert!(
        directory.join("log.truncated").exists(),
        "the cap sidecar is still written"
    );
}

/// The `/proc` state of one pid, or `None` when the entry is gone entirely.
fn proc_state(pid: u32) -> Option<char> {
    let bytes = fs::read(format!("/proc/{pid}/stat")).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    let (_, rest) = text.rsplit_once(')')?;
    rest.split_whitespace().next()?.chars().next()
}

/// Alive means a non-zombie process. Used only while the child is expected to
/// be running, before the failure is injected.
fn pid_is_live(pid: u32) -> bool {
    matches!(proc_state(pid), Some(state) if state != 'Z')
}

/// Reaped means no `/proc` entry at all. A zombie (`Z`) is NOT reaped: if the
/// launcher only signalled the child and dropped its `Child` handle, the entry
/// stays until this test process exits. This is what pins `child.wait()`.
fn pid_reaped(pid: u32) -> bool {
    proc_state(pid).is_none()
}

/// Stricter than `group_gone`: every `/proc` entry in the process group counts,
/// including zombies. Never applied to cancellation tests, where an unreaped
/// detached supervisor is expected and handled by the signal-only discipline.
fn group_fully_gone(pid: u32) -> bool {
    let target = pid as i32;
    let Ok(entries) = fs::read_dir("/proc") else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let Ok(text) = fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let Some((_, rest)) = text.rsplit_once(')') else {
            continue;
        };
        let mut fields = rest.split_whitespace();
        let Some(_state) = fields.next() else {
            continue;
        };
        let Some(pgrp) = fields.nth(1).and_then(|value| value.parse::<i32>().ok()) else {
            continue;
        };
        if pgrp == target {
            return false;
        }
    }
    true
}

/// B2 debt: a `set_running` write failure after the supervisor is detached
/// must terminate and reap that child, propagate the original typed error
/// without a host path, and let the caller finish the job Failed with the
/// project lock released. The real kiln supervisor waits for the durable
/// Running record (up to 10s), so it is still alive when the failure is
/// injected; no supervisor-binary override or shared env mutation is needed.
#[test]
fn a_set_running_failure_kills_and_reaps_the_detached_supervisor() {
    use summrise_kiln::build::start_supervisor_with;
    use summrise_kiln::JobError;

    let fixture = Fixture::new(
        "set-running-failure",
        PREFLIGHT_OK,
        &build_script_body(FINISH_EVENT, "", 0),
    );
    let arguments = vec![
        "--project".to_owned(),
        "alpha".to_owned(),
        "--json".to_owned(),
    ];
    let record = fixture
        .store
        .create("req-set-running-failure", "alpha", &arguments)
        .unwrap();
    assert_eq!(record.state, JobState::Queued);
    let lock = fixture.store.root.join("locks").join("alpha.lock");
    assert!(lock.exists(), "an accepted job holds the project lock");

    let seen_pid = std::cell::Cell::new(0u32);
    // The supervisor self-exits after its own 10s wait for a Running record.
    // A launcher that merely calls wait() without kill() therefore blocks for
    // ~10s; bound the seam's return well below that window to pin the kill.
    let started = Instant::now();
    let result = start_supervisor_with(
        &fixture.store,
        &fixture.config,
        &record,
        &fixture.root,
        &arguments,
        |job_id, pid, ticks| {
            assert_eq!(job_id, record.job_id);
            assert_ne!(pid, 0);
            assert!(
                pid_is_live(pid),
                "the detached supervisor must be alive when set_running fails"
            );
            let _ = ticks;
            seen_pid.set(pid);
            Err(JobError::Io)
        },
    );
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(3),
        "kill-and-reap must not wait for the supervisor's 10s self-exit timeout"
    );

    // (b) The original typed failure survives the seam unchanged.
    let failure = result.expect_err("a set_running failure must propagate");
    assert_eq!(failure.code(), JobError::Io.code());
    assert_eq!(failure.to_string(), JobError::Io.to_string());
    let host_path = fixture.root.to_string_lossy();
    assert!(
        !failure.to_string().contains(host_path.as_ref()),
        "the error must not carry a host path"
    );
    assert!(
        !format!("{failure:?}").contains(host_path.as_ref()),
        "the typed error must not carry a host path in its debug form"
    );

    // (a) Killed promptly (above), reaped (no zombie), and no group member
    // left. `pid_reaped` and `group_fully_gone` deliberately count zombies as
    // still present, so dropping `child.wait()` cannot pass this test.
    let pid = seen_pid.get();
    assert_ne!(pid, 0, "set_running must have been reached with a child");
    assert!(
        wait_for(Duration::from_secs(3), || pid_reaped(pid)),
        "the supervisor must be reaped, not left as a zombie"
    );
    assert!(
        wait_for(Duration::from_secs(3), || group_fully_gone(pid)),
        "no supervisor process group member (zombie included) may survive"
    );

    // (c) The caller's error arm (start_build, build.rs) finishes the job
    // Failed and releases the lock. SEAM LIMITATION: the seam is invoked
    // directly, so the test performs that exact transition with the real store
    // API rather than observing start_build do it; removing start_build's
    // finish() would therefore not be caught here. Production start_build is
    // unchanged and remains the sole owner of that step.
    let final_record = fixture
        .store
        .finish(&record.job_id, JobState::Failed, None, None)
        .unwrap();
    assert_eq!(final_record.state, JobState::Failed);
    assert!(final_record.state.is_terminal());
    assert!(
        !lock.exists(),
        "terminal finish must release the project lock"
    );
    let next = fixture
        .store
        .create("req-after-kill", "alpha", &arguments)
        .unwrap();
    assert_eq!(next.state, JobState::Queued, "the lock must be reusable");
}

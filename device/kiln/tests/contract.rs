//! The CLI↔MCP contract test that was missing from V1.
//!
//! Every case runs the real `kiln` binary (`CARGO_BIN_EXE_kiln`) with a real
//! work config and store, captures its one-line stdout envelope, and feeds
//! that exact text to `plugin::execute` through a fake broker executor. The
//! fake always answers `exit_code: Some(0)` because the broker reports the
//! command's exit status separately; only the CLI's stdout is the protocol.
//! Nothing here fabricates a successful CLI envelope. The artifact envelope
//! comes from a manifest written by `collect_artifacts_into`.

#![cfg(unix)]
// `plugin.rs` is compiled into this test crate through `#[path]`; its
// production-only executor and helpers are unused here by design.
#![allow(dead_code)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Map, Value};
use summrise_kiln::artifacts::collect_artifacts_into;
use summrise_kiln::envelope::{
    KIND_ARTIFACTS, KIND_BUILD_STARTED, KIND_ERROR, KIND_JOB_CANCEL, KIND_JOB_LOGS,
    KIND_JOB_STATUS, KIND_PREFLIGHT, KIND_PROJECTS,
};
use summrise_kiln::{JobState, JobStore, ProjectConfig, WorkConfig};
use summrise_plugin_sdk::{SdkError, SshExecRequest, SshExecResponse};

#[path = "../src/plugin/mod.rs"]
mod plugin;

const CALL: &str = "contract-call";
const PREFLIGHT_OK: &str = r#"{"ok":true,"checks":[{"id":"toolchain","status":"pass","message":"make found","next_action":null}],"drift":{"status":"clean","summary":"repository matches anchors"}}"#;
const FINISH_EVENT: &str = r#"{"event":"finished","ok":true,"summary":"build completed"}"#;
const UNKNOWN_JOB: &str = "j00000000000000000000000000000000";

static NEXT: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "kiln-contract-{label}-{}-{}",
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

/// A work-host fixture: real scripts, an owner-only work config, and a store.
struct Fixture {
    _dir: TempDir,
    root: PathBuf,
    store: JobStore,
    config_path: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let dir = TempDir::new(label);
        let root = dir.0.join("project");
        fs::create_dir_all(&root).unwrap();
        script(
            &root,
            "preflight.sh",
            &format!("printf '%s\\n' '{PREFLIGHT_OK}'\nexit 0"),
        );
        // Keep the durable state `running` while the plugin reads the start
        // envelope, and still produce a real artifact file.
        script(
            &root,
            "build.sh",
            &format!(
                "mkdir -p out\nprintf 'firmware-v1' > out/firmware.bin\nsleep 2\nprintf '%s\\n' '{FINISH_EVENT}'\nexit 0"
            ),
        );
        // The launcher's detached supervisor is the real kiln binary.
        std::env::set_var("KILN_SUPERVISOR_BIN", env!("CARGO_BIN_EXE_kiln"));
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
                    "env_file": null,
                    "allow_empty_artifacts": true
                }
            }
        }))
        .unwrap();
        let config_path = dir.0.join("projects.json");
        fs::write(&config_path, serde_json::to_string(&config).unwrap()).unwrap();
        set_mode(&config_path, 0o600);
        let store = JobStore::open(dir.0.join("state")).unwrap();
        Self {
            _dir: dir,
            root,
            store,
            config_path,
        }
    }

    /// Runs the real CLI with the exact argv shape the tool would send.
    fn cli(&self, args: &[&str]) -> (String, bool) {
        let output = Command::new(env!("CARGO_BIN_EXE_kiln"))
            .env("KILN_CONFIG", &self.config_path)
            .env("KILN_STATE", &self.store.root)
            .args(args)
            .output()
            .unwrap();
        let stdout = String::from_utf8(output.stdout).expect("CLI stdout is UTF-8");
        assert_eq!(
            stdout.lines().count(),
            1,
            "the CLI writes exactly one envelope line: {stdout}"
        );
        (stdout.trim_end().to_owned(), output.status.success())
    }

    fn project_config(&self) -> ProjectConfig {
        ProjectConfig {
            root: self.root.display().to_string(),
            preflight_script: "preflight.sh".to_owned(),
            build_script: "build.sh".to_owned(),
            package_mode: false,
            allowed_packages: Vec::new(),
            artifact_globs: vec!["out/*.bin".to_owned()],
            env_file: None,
            allow_empty_artifacts: true,
        }
    }
}

fn arguments(value: Value) -> Map<String, Value> {
    value.as_object().cloned().expect("arguments are an object")
}

enum Reply {
    /// A line captured from the real CLI.
    Stdout(String),
    /// Run the real CLI from the argv the plugin actually produced. This is
    /// how the generated-id path gets a matching real envelope.
    RunRealCli,
    /// Like `RunRealCli`, but also forwards the CLI's real exit status — the
    /// production path for typed failures, which exit nonzero.
    RealExit,
    Timeout,
    Io,
    Protocol,
    Refused,
}

struct FakeExecutor {
    reply: Reply,
    seen: Arc<Mutex<Vec<SshExecRequest>>>,
    config_path: PathBuf,
    state_root: PathBuf,
}

impl FakeExecutor {
    fn new(fixture: &Fixture, reply: Reply) -> Self {
        Self {
            reply,
            seen: Arc::new(Mutex::new(Vec::new())),
            config_path: fixture.config_path.clone(),
            state_root: fixture.store.root.clone(),
        }
    }
}

impl plugin::Executor for FakeExecutor {
    async fn exec(
        &self,
        _call_token: &str,
        request: SshExecRequest,
    ) -> Result<SshExecResponse, SdkError> {
        self.seen.lock().unwrap().push(request.clone());
        let (stdout, exit_code) = match &self.reply {
            Reply::Stdout(text) => (text.clone(), Some(0)),
            Reply::RunRealCli | Reply::RealExit => {
                let args: Vec<&str> = request.argv.iter().skip(1).map(String::as_str).collect();
                let output = Command::new(env!("CARGO_BIN_EXE_kiln"))
                    .env("KILN_CONFIG", &self.config_path)
                    .env("KILN_STATE", &self.state_root)
                    .args(&args)
                    .output()
                    .expect("the real kiln binary runs");
                let stdout = String::from_utf8(output.stdout)
                    .expect("CLI stdout is UTF-8")
                    .trim_end()
                    .to_owned();
                let code = if matches!(self.reply, Reply::RealExit) {
                    output.status.code()
                } else {
                    Some(0)
                };
                (stdout, code)
            }
            Reply::Timeout => return Err(SdkError::Timeout),
            Reply::Io => return Err(SdkError::Io),
            Reply::Protocol => return Err(SdkError::Protocol),
            Reply::Refused => {
                return Err(SdkError::Refused("denied by the test broker".to_owned()))
            }
        };
        Ok(SshExecResponse {
            exit_code,
            stdout,
            stderr: String::new(),
            duration_ms: 1,
            stdout_truncated: false,
            stderr_truncated: false,
        })
    }

    fn secrets(&self) -> Vec<String> {
        Vec::new()
    }
}

const BARE_NAMES: [&str; 7] = [
    "projects",
    "preflight",
    "build.start",
    "job.status",
    "job.logs",
    "job.cancel",
    "artifacts",
];

fn assert_bare_catalogue() {
    let list = plugin::tools_list();
    let names: Vec<&str> = list["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, BARE_NAMES);
}

/// Captures one real CLI envelope, runs it through the plugin, and checks the
/// wire name, the CLI kind, the argv shape and the tool's payload.
async fn check(
    fixture: &Fixture,
    name: &str,
    kind: &str,
    args: Value,
    cli_args: &[&str],
    expected_tail: &[&str],
    validate: impl Fn(&Value),
) {
    assert_bare_catalogue();
    let (stdout, ok) = fixture.cli(cli_args);
    assert!(ok, "{name} CLI failed: {stdout}");
    let envelope: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(envelope["kind"], kind, "{name}: {stdout}");
    assert_eq!(envelope["ok"], true, "{name}: {stdout}");
    if let (Some(id), Some(returned)) = (
        args.get("request_id").and_then(Value::as_str),
        envelope.get("request_id").and_then(Value::as_str),
    ) {
        assert_eq!(
            returned, id,
            "{name}: the real CLI echoes --request-id verbatim"
        );
    }

    let executor = FakeExecutor::new(fixture, Reply::Stdout(stdout));
    let spec = plugin::tool(name).unwrap_or_else(|| panic!("tool {name} must exist"));
    let outcome = plugin::execute(&executor, spec, &arguments(args), CALL).await;
    assert!(!outcome.is_error, "{name}: {}", outcome.payload);
    validate(&outcome.payload);

    let seen = executor.seen.lock().unwrap();
    assert_eq!(seen.len(), 1, "{name}: exactly one broker call");
    assert_eq!(seen[0].tool_name, format!("kiln.{name}"), "{name}");
    assert_eq!(seen[0].profile, plugin::PROFILE, "{name}");
    let argv = &seen[0].argv;
    let n = expected_tail.len();
    assert_eq!(&argv[1..1 + n], expected_tail, "{name}");
    if expected_tail.contains(&"--request-id") {
        // build.start keeps its id in the middle of the argv; no suffix.
        assert_eq!(argv.len(), n + 1, "{name}: {argv:?}");
    } else {
        assert_eq!(argv.len(), n + 3, "{name}: {argv:?}");
        assert_eq!(argv[1 + n], "--request-id", "{name}");
        assert!(argv[2 + n].starts_with("kiln-"), "{name}: {argv:?}");
    }
}

#[tokio::test]
async fn all_seven_tools_accept_the_real_cli_envelopes() {
    let fixture = Fixture::new("seven");

    // Start one real job, then write its manifest with real production code.
    // No pre-existing job may hold the project lock when build.start runs.
    let (first_start, ok) = fixture.cli(&[
        "--json",
        "build",
        "start",
        "--project",
        "alpha",
        "--request-id",
        "req-contract-start",
    ]);
    assert!(ok, "the real start call failed: {first_start}");
    let started: Value = serde_json::from_str(&first_start).unwrap();
    let job_id = started["data"]["job_id"].as_str().unwrap().to_owned();
    let job = fixture.store.get(&job_id).unwrap().unwrap();
    // The detached script may not have written its artifact yet; write the
    // real source file deterministically before collecting it.
    fs::create_dir_all(fixture.root.join("out")).unwrap();
    fs::write(fixture.root.join("out/firmware.bin"), b"firmware-v1").unwrap();
    let manifest =
        collect_artifacts_into(&fixture.project_config(), &job, &fixture.store.root).unwrap();
    assert_eq!(manifest.entries.len(), 1);

    check(
        &fixture,
        "projects",
        KIND_PROJECTS,
        json!({}),
        &["--json", "projects", "list"],
        &["--json", "projects", "list"],
        |payload| assert!(payload["projects"].is_array()),
    )
    .await;
    check(
        &fixture,
        "preflight",
        KIND_PREFLIGHT,
        json!({"project": "alpha"}),
        &["--json", "preflight", "--project", "alpha"],
        &["--json", "preflight", "--project", "alpha"],
        |payload| assert!(payload["report"]["checks"].is_array()),
    )
    .await;
    check(
        &fixture,
        "build.start",
        KIND_BUILD_STARTED,
        json!({"project": "alpha", "request_id": "req-contract-start"}),
        &[
            "--json",
            "build",
            "start",
            "--project",
            "alpha",
            "--request-id",
            "req-contract-start",
        ],
        &[
            "--json",
            "build",
            "start",
            "--project",
            "alpha",
            "--request-id",
            "req-contract-start",
        ],
        |payload| {
            assert_eq!(payload["request_id"], "req-contract-start");
            assert_eq!(payload["state"], "running", "report the durable state");
            assert!(payload["job_id"].as_str().unwrap().starts_with('j'));
        },
    )
    .await;
    check(
        &fixture,
        "job.status",
        KIND_JOB_STATUS,
        json!({"job_id": job_id}),
        &["--json", "job", "status", "--job", &job_id],
        &["--json", "job", "status", "--job", &job_id],
        |payload| {
            assert_eq!(payload["status"]["job_id"], job_id);
            assert!(payload["status"]["state"].is_string());
        },
    )
    .await;
    check(
        &fixture,
        "job.logs",
        KIND_JOB_LOGS,
        json!({"job_id": job_id}),
        &["--json", "job", "logs", "--job", &job_id],
        &["--json", "job", "logs", "--job", &job_id, "--limit", "8192"],
        |payload| assert!(payload["logs"]["rows"].is_array()),
    )
    .await;
    check(
        &fixture,
        "job.cancel",
        KIND_JOB_CANCEL,
        json!({"job_id": job_id}),
        &["--json", "job", "cancel", "--job", &job_id],
        &["--json", "job", "cancel", "--job", &job_id],
        |payload| assert_eq!(payload["state"], "cancelled"),
    )
    .await;
    let expected_sha = manifest.entries[0].sha256.clone();
    check(
        &fixture,
        "artifacts",
        KIND_ARTIFACTS,
        json!({"job_id": job_id}),
        &["--json", "artifacts", "list", "--job", &job_id],
        &["--json", "artifacts", "list", "--job", &job_id],
        |payload| {
            let artifacts = &payload["artifacts"];
            assert_eq!(artifacts["job_id"], job_id, "echo the validated job id");
            assert_eq!(artifacts["total"], 1);
            assert_eq!(artifacts["items"][0]["relative_path"], "out/firmware.bin");
            assert_eq!(artifacts["items"][0]["len"], 11);
            assert_eq!(artifacts["items"][0]["sha256"], expected_sha);
        },
    )
    .await;
}

#[tokio::test]
async fn a_real_cli_error_envelope_keeps_its_typed_code() {
    let fixture = Fixture::new("error");
    let (stdout, ok) = fixture.cli(&["--json", "job", "status", "--job", UNKNOWN_JOB]);
    assert!(!ok, "an unknown job is a CLI failure");
    let envelope: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(envelope["kind"], KIND_ERROR);
    assert_eq!(envelope["code"], "not_found");

    let executor = FakeExecutor::new(&fixture, Reply::Stdout(stdout));
    let spec = plugin::tool("job.status").unwrap();
    let outcome = plugin::execute(
        &executor,
        spec,
        &arguments(json!({"job_id": UNKNOWN_JOB})),
        CALL,
    )
    .await;
    assert!(outcome.is_error);
    assert_eq!(outcome.payload["code"], "not_found");
    assert_ne!(outcome.payload["code"], "protocol");

    // The real CLI exits nonzero for typed failures; the code must still win
    // over the exit status (R3), not be collapsed into `remote_failed`.
    let real_exit = FakeExecutor::new(&fixture, Reply::RealExit);
    let outcome = plugin::execute(
        &real_exit,
        spec,
        &arguments(json!({"job_id": UNKNOWN_JOB})),
        CALL,
    )
    .await;
    assert!(outcome.is_error);
    assert_eq!(outcome.payload["code"], "not_found");
    assert_eq!(
        real_exit.seen.lock().unwrap()[0].tool_name,
        "kiln.job.status"
    );
}

/// Task 1, pinned against the real binary. A durable job whose state is
/// `unknown` makes the CLI emit a truthful `job.status` envelope; the real
/// `plugin::execute` must turn it into `isError:true` + `unknown_state`,
/// never a successful tool result. `Reply::RunRealCli` runs the actual CLI
/// from the argv the plugin produced, so no success envelope is fabricated.
#[tokio::test]
async fn real_cli_job_status_unknown_state_is_an_error() {
    let fixture = Fixture::new("real-unknown");
    let record = fixture
        .store
        .create("req-real-unknown", "alpha", &[])
        .unwrap();
    let job_id = record.job_id.clone();
    // `unknown` is a terminal, in-vocabulary durable state; the CLI reports
    // it truthfully and only the MCP boundary rejects it as success.
    fixture
        .store
        .transition(&job_id, JobState::Unknown)
        .unwrap();

    let executor = FakeExecutor::new(&fixture, Reply::RunRealCli);
    let outcome = plugin::execute(
        &executor,
        plugin::tool("job.status").unwrap(),
        &arguments(json!({"job_id": job_id, "request_id": "req-real-unknown"})),
        CALL,
    )
    .await;
    assert!(outcome.is_error, "{}", outcome.payload);
    assert_eq!(outcome.payload["code"], "unknown_state");
    assert_eq!(
        executor.seen.lock().unwrap()[0].tool_name,
        "kiln.job.status"
    );

    // The envelope that came back really was the CLI's truthful `unknown`,
    // so an accepted success would have been a boundary bug, not a fixture.
    let (stdout, ok) = fixture.cli(&[
        "--json",
        "job",
        "status",
        "--job",
        &job_id,
        "--request-id",
        "req-real-unknown",
    ]);
    assert!(ok, "{stdout}");
    let envelope: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(envelope["kind"], KIND_JOB_STATUS, "{stdout}");
    assert_eq!(envelope["data"]["state"], "unknown", "{stdout}");
    assert_eq!(envelope["request_id"], "req-real-unknown", "{stdout}");
}

/// Task 2, pinned against the real binary. The real CLI stamps the exact
/// `--request-id` it received onto the envelope, so replaying that envelope
/// to a caller who asked for a different id must be refused as
/// `wrong_target` before any of its data is published.
#[tokio::test]
async fn real_cli_mismatched_request_id_is_wrong_target() {
    let fixture = Fixture::new("real-wrong-target");
    let record = fixture
        .store
        .create("req-real-target", "alpha", &[])
        .unwrap();
    let job_id = record.job_id.clone();

    // Capture a genuine CLI envelope addressed to one caller.
    let (stdout, ok) = fixture.cli(&[
        "--json",
        "job",
        "status",
        "--job",
        &job_id,
        "--request-id",
        "req-real-target",
    ]);
    assert!(ok, "{stdout}");
    let envelope: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(envelope["kind"], KIND_JOB_STATUS, "{stdout}");
    assert_eq!(envelope["request_id"], "req-real-target", "{stdout}");
    assert_eq!(
        envelope["data"]["request_id"], "req-real-target",
        "{stdout}"
    );

    // Hand that exact envelope to a different caller through the real
    // `plugin::execute`; the argv now carries a different id.
    let executor = FakeExecutor::new(&fixture, Reply::Stdout(stdout));
    let outcome = plugin::execute(
        &executor,
        plugin::tool("job.status").unwrap(),
        &arguments(json!({"job_id": job_id, "request_id": "req-other-caller"})),
        CALL,
    )
    .await;
    assert!(outcome.is_error, "{}", outcome.payload);
    assert_eq!(outcome.payload["code"], "wrong_target");
    assert_eq!(
        executor.seen.lock().unwrap()[0].tool_name,
        "kiln.job.status"
    );
}

#[tokio::test]
async fn a_generated_request_id_is_the_one_sent_to_the_real_cli() {
    let fixture = Fixture::new("generated-id");
    let executor = FakeExecutor::new(&fixture, Reply::RunRealCli);
    let spec = plugin::tool("build.start").unwrap();
    let outcome = plugin::execute(
        &executor,
        spec,
        &arguments(json!({"project": "alpha"})),
        CALL,
    )
    .await;
    assert!(!outcome.is_error, "{}", outcome.payload);

    let seen = executor.seen.lock().unwrap();
    let sent = seen[0]
        .argv
        .iter()
        .position(|arg| arg == "--request-id")
        .and_then(|index| seen[0].argv.get(index + 1))
        .expect("a generated id is always sent");
    assert!(sent.starts_with("kiln-"), "{sent}");
    assert_eq!(outcome.payload["request_id"].as_str(), Some(sent.as_str()));
    assert_eq!(outcome.payload["state"], "running");
}

#[tokio::test]
async fn a_lost_acknowledgement_returns_unknown_with_the_exact_request_id() {
    let fixture = Fixture::new("lost-ack");
    let spec = plugin::tool("build.start").unwrap();

    let executor = FakeExecutor::new(&fixture, Reply::Timeout);
    let outcome = plugin::execute(
        &executor,
        spec,
        &arguments(json!({"project": "alpha", "request_id": "req-lost"})),
        CALL,
    )
    .await;
    assert!(outcome.is_error);
    assert_eq!(outcome.payload["code"], "unknown");
    assert_eq!(outcome.payload["state"], "unknown");
    assert_eq!(outcome.payload["request_id"], "req-lost");
    assert!(outcome.payload["message"]
        .as_str()
        .unwrap()
        .contains("retry build.start"));

    // A generated id is reconciled with the same exact string.
    let generated = FakeExecutor::new(&fixture, Reply::Timeout);
    let outcome = plugin::execute(
        &generated,
        spec,
        &arguments(json!({"project": "alpha"})),
        CALL,
    )
    .await;
    let sent = {
        let seen = generated.seen.lock().unwrap();
        seen[0]
            .argv
            .iter()
            .position(|arg| arg == "--request-id")
            .and_then(|index| seen[0].argv.get(index + 1))
            .expect("a generated id is always sent")
            .clone()
    };
    assert_eq!(outcome.payload["request_id"].as_str(), Some(sent.as_str()));

    // A broken channel also counts as "may have been delivered".
    let io = FakeExecutor::new(&fixture, Reply::Io);
    let outcome = plugin::execute(
        &io,
        spec,
        &arguments(json!({"project": "alpha", "request_id": "req-io"})),
        CALL,
    )
    .await;
    assert_eq!(outcome.payload["code"], "unknown");
    assert_eq!(outcome.payload["request_id"], "req-io");

    // Non-build tools never get a reconcile payload, and a refusal is not a
    // delivery.
    let timeout_status = FakeExecutor::new(&fixture, Reply::Timeout);
    let outcome = plugin::execute(
        &timeout_status,
        plugin::tool("job.status").unwrap(),
        &arguments(json!({"job_id": UNKNOWN_JOB})),
        CALL,
    )
    .await;
    assert_eq!(outcome.payload["code"], "broker_unavailable");
    let refused = FakeExecutor::new(&fixture, Reply::Refused);
    let outcome = plugin::execute(
        &refused,
        spec,
        &arguments(json!({"project": "alpha", "request_id": "req-refused"})),
        CALL,
    )
    .await;
    assert_eq!(outcome.payload["code"], "broker_refused");
}

#[tokio::test]
async fn malformed_remote_envelopes_fail_closed() {
    let fixture = Fixture::new("malformed");

    // An unknown durable state is never success (R7).
    let envelope = json!({
        "ok": true, "kind": KIND_BUILD_STARTED, "message": "done",
        "data": {"job_id": "job-9", "request_id": "req-x", "state": "unknown"}
    })
    .to_string();
    let executor = FakeExecutor::new(&fixture, Reply::Stdout(envelope));
    let outcome = plugin::execute(
        &executor,
        plugin::tool("build.start").unwrap(),
        &arguments(json!({"project": "alpha", "request_id": "req-x"})),
        CALL,
    )
    .await;
    assert_eq!(outcome.payload["code"], "unknown_state");

    // An invalid typed code is a protocol failure, not a remote code (R3).
    let envelope = json!({
        "ok": false, "kind": KIND_ERROR, "message": "no", "code": "BAD-CODE"
    })
    .to_string();
    let executor = FakeExecutor::new(&fixture, Reply::Stdout(envelope));
    let outcome = plugin::execute(
        &executor,
        plugin::tool("job.status").unwrap(),
        &arguments(json!({"job_id": UNKNOWN_JOB})),
        CALL,
    )
    .await;
    assert!(outcome.is_error);
    assert_eq!(outcome.payload["code"], "protocol");

    // An artifact envelope whose total disagrees with its items is refused.
    let envelope = json!({
        "ok": true, "kind": KIND_ARTIFACTS, "message": "done",
        "data": {"job_id": "job-1", "items": [], "total": 1}
    })
    .to_string();
    let executor = FakeExecutor::new(&fixture, Reply::Stdout(envelope));
    let outcome = plugin::execute(
        &executor,
        plugin::tool("artifacts").unwrap(),
        &arguments(json!({"job_id": "job-1"})),
        CALL,
    )
    .await;
    assert!(outcome.is_error);
    assert_eq!(outcome.payload["code"], "artifacts_invalid");
}

/// Seeds a real job record plus its real `build.log` with complete ~1 KiB
/// lines. The lines are redaction-safe (no token is both ≥32 chars and mixed
/// letter/digit), so each rendered row equals the line that was written.
fn seed_log_job(fixture: &Fixture, request_id: &str, lines: usize) -> (String, usize, Vec<String>) {
    let record = fixture.store.create(request_id, "alpha", &[]).unwrap();
    let job_id = record.job_id.clone();
    let dir = fixture.store.root.join("jobs").join(&job_id);
    fs::create_dir_all(&dir).unwrap();
    let mut expected = Vec::with_capacity(lines);
    let mut content = String::new();
    for index in 0..lines {
        let mut line = format!("row {index:04} ");
        while line.len() < 1023 {
            line.push_str("abcdefghij ");
        }
        line.truncate(1023);
        assert_eq!(line.len(), 1023);
        expected.push(line.clone());
        content.push_str(&line);
        content.push('\n');
    }
    let path = dir.join("build.log");
    fs::write(&path, &content).unwrap();
    set_mode(&path, 0o600);
    (job_id, content.len(), expected)
}

#[tokio::test]
async fn mcp_job_logs_pages_past_10k_bytes() {
    let fixture = Fixture::new("mcp-pages");
    let (job_id, log_bytes, expected) = seed_log_job(&fixture, "req-mcp-pages", 26);
    assert!(log_bytes >= 24 * 1024, "only {log_bytes} bytes were seeded");

    let executor = FakeExecutor::new(&fixture, Reply::RunRealCli);
    let spec = plugin::tool("job.logs").unwrap();
    let mut collected: Vec<String> = Vec::new();
    let mut cursor: Option<u64> = None;
    let mut pages = 0usize;
    for page_index in 0..8 {
        let start = cursor.unwrap_or(0);
        let mut args = json!({"job_id": job_id});
        if let Some(offset) = cursor {
            args["cursor"] = json!(offset);
        }
        let outcome = plugin::execute(&executor, spec, &arguments(args), CALL).await;
        assert!(!outcome.is_error, "page {page_index}: {}", outcome.payload);
        let wire = serde_json::to_string(&outcome.payload).unwrap();
        assert!(!wire.contains("output_cap"), "page {page_index}: {wire}");
        assert!(
            wire.len() < 64 * 1024,
            "serialized page is {} bytes",
            wire.len()
        );
        if page_index == 0 {
            let seen = executor.seen.lock().unwrap();
            let has_default_limit = seen[0]
                .argv
                .windows(2)
                .any(|pair| pair[0] == "--limit" && pair[1] == "8192");
            assert!(has_default_limit, "argv: {:?}", seen[0].argv);
        }
        let page = &outcome.payload["logs"];
        let rows = page["rows"].as_array().unwrap();
        assert!(!rows.is_empty(), "page {page_index} must carry rows");
        for row in rows {
            collected.push(row.as_str().unwrap().to_owned());
        }
        let next = page["next_cursor"].as_u64().unwrap();
        let consumed = next - start;
        assert!(
            consumed <= 8 * 1024,
            "page {page_index} consumed {consumed} raw log bytes"
        );
        if page_index == 1 {
            assert!(next > 10_000, "page 2 cursor {next} must pass 10 KiB");
        }
        pages += 1;
        cursor = Some(next);
        if next >= log_bytes as u64 {
            break;
        }
    }
    assert_eq!(
        collected, expected,
        "the pages must cover every line exactly once, in order"
    );
    assert_eq!(
        executor.seen.lock().unwrap().len(),
        pages,
        "one call per page"
    );
}

#[tokio::test]
async fn mcp_job_logs_large_log_default_page_is_not_an_error() {
    let fixture = Fixture::new("mcp-big");
    let (job_id, log_bytes, _expected) = seed_log_job(&fixture, "req-mcp-big", 64);
    assert!(log_bytes >= 60 * 1024, "only {log_bytes} bytes were seeded");

    let executor = FakeExecutor::new(&fixture, Reply::RunRealCli);
    let spec = plugin::tool("job.logs").unwrap();
    let outcome =
        plugin::execute(&executor, spec, &arguments(json!({"job_id": job_id})), CALL).await;
    assert!(!outcome.is_error, "{}", outcome.payload);
    let wire = serde_json::to_string(&outcome.payload).unwrap();
    assert!(wire.len() < 64 * 1024, "page was {} bytes", wire.len());
    let page = &outcome.payload["logs"];
    assert_eq!(page["next_cursor"].as_u64().unwrap(), 8 * 1024);
    assert_eq!(page["rows"].as_array().unwrap().len(), 8);
}

#[tokio::test]
async fn a_protocol_error_on_build_start_is_an_unknown_acknowledgement() {
    let fixture = Fixture::new("protocol-ack");
    let spec = plugin::tool("build.start").unwrap();

    let executor = FakeExecutor::new(&fixture, Reply::Protocol);
    let outcome = plugin::execute(
        &executor,
        spec,
        &arguments(json!({"project": "alpha", "request_id": "req-protocol"})),
        CALL,
    )
    .await;
    assert!(outcome.is_error, "{}", outcome.payload);
    assert_eq!(outcome.payload["code"], "unknown");
    assert_eq!(outcome.payload["state"], "unknown");
    assert_eq!(outcome.payload["request_id"], "req-protocol");
    assert!(outcome.payload["message"]
        .as_str()
        .unwrap()
        .contains("retry build.start"));

    // A generated id must be the exact one echoed back to the caller.
    let generated = FakeExecutor::new(&fixture, Reply::Protocol);
    let outcome = plugin::execute(
        &generated,
        spec,
        &arguments(json!({"project": "alpha"})),
        CALL,
    )
    .await;
    let sent = {
        let seen = generated.seen.lock().unwrap();
        seen[0]
            .argv
            .iter()
            .position(|arg| arg == "--request-id")
            .and_then(|index| seen[0].argv.get(index + 1))
            .expect("a generated id is always sent")
            .clone()
    };
    assert_eq!(outcome.payload["code"], "unknown");
    assert_eq!(outcome.payload["request_id"].as_str(), Some(sent.as_str()));

    // Other tools have no durable side effect, so a dropped response stays a
    // broker failure rather than an unknown acknowledgement.
    let status = FakeExecutor::new(&fixture, Reply::Protocol);
    let outcome = plugin::execute(
        &status,
        plugin::tool("job.status").unwrap(),
        &arguments(json!({"job_id": UNKNOWN_JOB})),
        CALL,
    )
    .await;
    assert!(outcome.is_error);
    assert_eq!(outcome.payload["code"], "broker_unavailable");
}

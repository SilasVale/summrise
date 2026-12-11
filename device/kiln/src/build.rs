//! Bounded, cancellable build execution with durable job state.

use std::fs;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::artifacts::{collect_artifacts, set_store_root};
use crate::cli::{contained_file, load_work_config, CliError, CliResult};
use crate::config::WorkConfig;
use crate::jobs::{JobError, JobRecord, JobState, JobStore};
use crate::logs::{self, LogCap, LogPage, MAX_BUILD_LOG_BYTES};
use crate::scripts::{
    build_environment, canonical_root, configured_secret_values, fixed_environment,
    require_executable, run_preflight,
};

// Must match the store's MAX_SUMMARY_BYTES (jobs.rs): a longer summary would
// make finish() reject a genuinely successful build and reconcile it Unknown.
const MAX_SUMMARY_BYTES: usize = 1024;
const MAX_JOBS: u32 = 256;
#[cfg(unix)]
const CANCEL_GRACE: Duration = Duration::from_secs(5);

/// A safe, typed view of a durable job record: no host paths or arguments.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct JobStatus {
    pub job_id: String,
    pub request_id: String,
    pub project: String,
    pub state: JobState,
    pub exit_code: Option<i32>,
    pub summary: Option<String>,
}

impl From<&JobRecord> for JobStatus {
    fn from(record: &JobRecord) -> Self {
        Self {
            job_id: record.job_id.clone(),
            request_id: record.request_id.clone(),
            project: record.project.clone(),
            state: record.state,
            exit_code: record.exit_code,
            summary: record.summary.clone(),
        }
    }
}

/// The private descriptor the supervisor reads to reconstruct one build.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestDescriptor {
    job_id: String,
    project: String,
    arguments: Vec<String>,
    /// The exact work config that authorized this job. Persisted in the
    /// owner-only job directory so the detached supervisor never depends on
    /// the caller's environment or a config that may change before it runs.
    config: WorkConfig,
    /// Configured `env.json` values resolved when this job was authorized, so
    /// the detached supervisor can redact them in the raw log at rest. This
    /// descriptor is written 0600 in the owner-only job directory — the same
    /// protection as `env.json` itself — and these values are never rendered
    /// in an error sentence or any display text. `default` keeps a previously
    /// written descriptor readable without weakening that boundary.
    #[serde(default)]
    values: Vec<String>,
}

fn error(error: JobError) -> CliError {
    CliError::new(error.code(), error.to_string())
}

fn job_directory(store: &JobStore, job_id: &str) -> PathBuf {
    store.root.join("jobs").join(job_id)
}

/// Validates inputs and runs preflight, then durably starts a detached build.
///
/// A failing preflight creates no job. Once a record exists, every later
/// failure finishes it so no project lock is leaked.
pub fn start_build(
    store: &JobStore,
    config: &WorkConfig,
    project: &str,
    package: Option<&str>,
    jobs: Option<u32>,
    request_id: &str,
) -> CliResult<JobRecord> {
    if request_id.is_empty()
        || request_id.len() > 128
        || !request_id.bytes().all(|byte| (0x20..=0x7e).contains(&byte))
    {
        return Err(CliError::new("invalid_request", "invalid job request"));
    }
    if jobs.is_some_and(|count| count == 0 || count > MAX_JOBS) {
        return Err(CliError::new("invalid_request", "invalid job request"));
    }
    let settings = config
        .projects
        .get(project)
        .ok_or_else(|| CliError::new("unknown_project", "unknown project"))?;
    match (settings.package_mode, package) {
        (true, Some(name))
            if settings
                .allowed_packages
                .iter()
                .any(|allowed| allowed == name) => {}
        (true, Some(_)) => {
            return Err(CliError::new("unknown_package", "unknown package"));
        }
        (true, None) => {
            return Err(CliError::new(
                "invalid_request",
                "this project requires a package",
            ));
        }
        (false, Some(_)) => {
            return Err(CliError::new(
                "invalid_request",
                "this project does not allow packages",
            ));
        }
        (false, None) => {}
    }
    let mut arguments = vec!["--project".to_owned(), project.to_owned()];
    if let Some(name) = package {
        arguments.push("--package".to_owned());
        arguments.push(name.to_owned());
    }
    if let Some(count) = jobs {
        arguments.push("--jobs".to_owned());
        arguments.push(count.to_string());
    }
    arguments.push("--json".to_owned());

    // Every success return path carries the durable record — including its
    // untrusted, status-bounded `finished.summary` — out to the CLI. Redact
    // configured values on all of them, not just the create-conflict path.
    let redact_record = |mut record: JobRecord| {
        redact_summary_with(&project_secret_values(config, project), &mut record.summary);
        record
    };

    // A lost-acknowledgement retry must return the durable job before running
    // a fresh preflight or spawning anything. `create` remains the atomic
    // authority for genuinely new jobs.
    if let Some(existing) = store
        .find_request(request_id, project, &arguments)
        .map_err(error)?
    {
        return Ok(redact_record(existing));
    }

    // Fail closed before any durable state exists.
    run_preflight(config, project)?;

    let root = canonical_root(&settings.root)?;
    let script = contained_file(&root, &settings.build_script)?;
    require_executable(&script)?;

    let record = store
        .create(request_id, project, &arguments)
        .map_err(error)?;
    // `create` is idempotent: a retry with the same request id may return an
    // existing job. Never spawn a second supervisor for it.
    if record.state != JobState::Queued {
        return Ok(redact_record(record));
    }
    let outcome = start_supervisor(store, config, &record, &root, &arguments);
    match outcome {
        Ok(record) => Ok(redact_record(record)),
        Err(failure) => {
            let _ = store.finish(&record.job_id, JobState::Failed, None, None);
            Err(failure)
        }
    }
}

/// The store root used by every CLI invocation.
pub fn state_root() -> CliResult<PathBuf> {
    if let Some(path) = std::env::var_os("KILN_STATE") {
        return Ok(PathBuf::from(path));
    }
    let home = std::env::var_os("HOME")
        .ok_or_else(|| CliError::new("config_unavailable", "job store is unavailable"))?;
    Ok(PathBuf::from(home)
        .join(".local")
        .join("share")
        .join("kiln")
        .join("state"))
}

fn start_supervisor(
    store: &JobStore,
    config: &WorkConfig,
    record: &JobRecord,
    root: &Path,
    arguments: &[String],
) -> CliResult<JobRecord> {
    start_supervisor_with(
        store,
        config,
        record,
        root,
        arguments,
        |job_id, pid, ticks| store.set_running(job_id, pid, ticks),
    )
}

/// Internal seam for the B2 kill-and-reap test. Production callers reach this
/// only through [`start_supervisor`], which supplies the real
/// `JobStore::set_running`; the injected closure is the single point where a
/// test can fail that durable write while the supervisor is already detached.
/// The body below is otherwise the production path unchanged.
#[doc(hidden)]
pub fn start_supervisor_with<F>(
    store: &JobStore,
    config: &WorkConfig,
    record: &JobRecord,
    root: &Path,
    arguments: &[String],
    set_running: F,
) -> CliResult<JobRecord>
where
    F: FnOnce(&str, u32, Option<u64>) -> Result<JobRecord, JobError>,
{
    let directory = job_directory(store, &record.job_id);
    fs::create_dir_all(&directory).map_err(|_| CliError::new("io", "job store is unavailable"))?;
    let descriptor = RequestDescriptor {
        job_id: record.job_id.clone(),
        project: record.project.clone(),
        arguments: arguments.to_vec(),
        config: config.clone(),
        values: project_secret_values(config, &record.project),
    };
    write_descriptor(&directory.join("request.json"), &descriptor)?;
    let log_path = directory.join("build.log");
    let log = logs::open_log(&log_path)?;

    let executable = current_executable()?;
    let stdin =
        fs::File::open("/dev/null").map_err(|_| CliError::new("io", "job store is unavailable"))?;
    let supervisor_stdout = log
        .try_clone()
        .map_err(|_| CliError::new("io", "job store is unavailable"))?;
    let supervisor_stderr = log
        .try_clone()
        .map_err(|_| CliError::new("io", "job store is unavailable"))?;
    let mut command = std::process::Command::new(executable);
    command
        .args(["--json", "job", "supervise", "--job", &record.job_id])
        .env_clear();
    // The supervisor gets only the minimal fixed environment: no caller
    // secrets, and the exact store root of the caller's JobStore.
    for (key, value) in fixed_environment() {
        command.env(key, value);
    }
    command
        .env("KILN_STATE", &store.root)
        .current_dir(root)
        .stdin(stdin)
        .stdout(supervisor_stdout)
        .stderr(supervisor_stderr);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command
        .spawn()
        .map_err(|_| CliError::new("spawn_failed", "build could not start"))?;
    let pid = child.id();
    #[cfg(unix)]
    let ticks = process_start_ticks(pid);
    #[cfg(not(unix))]
    let ticks = None;
    match set_running(&record.job_id, pid, ticks) {
        Ok(running) => Ok(running),
        Err(failure) => {
            // The supervisor is already detached. If we cannot durably record
            // that it owns this job, its state/ownership gate will refuse to
            // run, but terminate it as well so no stray process is left behind.
            // Best-effort reap; the job is finished Failed by the caller.
            let _ = child.kill();
            let _ = child.wait();
            Err(error(failure))
        }
    }
}

fn write_descriptor(path: &Path, descriptor: &RequestDescriptor) -> CliResult<()> {
    let bytes = serde_json::to_vec(descriptor)
        .map_err(|_| CliError::new("io", "job store is unavailable"))?;
    let temporary = path.with_extension("json.tmp");
    {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options
            .open(&temporary)
            .map_err(|_| CliError::new("io", "job store is unavailable"))?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|_| CliError::new("io", "job store is unavailable"))?;
    }
    fs::rename(&temporary, path).map_err(|_| CliError::new("io", "job store is unavailable"))
}

fn current_executable() -> CliResult<PathBuf> {
    // Embedders and integration tests run library code from a harness binary;
    // they may name the real kiln executable explicitly. The override is
    // absolute and is never forwarded to the build script's environment.
    if let Some(path) = std::env::var_os("KILN_SUPERVISOR_BIN") {
        let path = PathBuf::from(path);
        if path.is_absolute() && path.is_file() {
            return Ok(path);
        }
        return Err(CliError::new("spawn_failed", "build could not start"));
    }
    std::env::current_exe().map_err(|_| CliError::new("spawn_failed", "build could not start"))
}

/// Reads a capped, safe summary from a finished build event.
fn bounded_summary(value: Option<&serde_json::Value>) -> Option<String> {
    let raw = value
        .and_then(|event| event.get("summary"))
        .and_then(|summary| summary.as_str())?;
    let mut text = String::with_capacity(raw.len().min(MAX_SUMMARY_BYTES));
    for character in raw.chars() {
        if text.len() + character.len_utf8() > MAX_SUMMARY_BYTES {
            break;
        }
        text.push(character);
    }
    if text.is_empty() || text.chars().any(char::is_control) {
        None
    } else {
        Some(text)
    }
}

/// Supervisor entry point. Writes no protocol output; only an exit code.
pub fn supervise(store: &JobStore, job_id: &str) -> i32 {
    match supervise_inner(store, job_id) {
        Ok(()) => 0,
        Err(()) => 1,
    }
}

/// Fail-closed ownership gate for the detached supervisor (security I4).
///
/// The build script may only run when the durable record says *this exact
/// process* owns the job. `Queued` means the launcher has not published our
/// pid yet; any terminal state means the job was finished without us (for
/// example a cancel, or a `set_running` failure). In neither case may the
/// supervisor create side effects on the work host. Keeping the predicate in
/// its own function makes it directly unit-testable without spawning a child.
pub fn supervisor_may_execute(record: &JobRecord) -> bool {
    if record.state != JobState::Running {
        return false;
    }
    #[cfg(unix)]
    if record.pid != Some(std::process::id()) {
        return false;
    }
    true
}

fn supervise_inner(store: &JobStore, job_id: &str) -> Result<(), ()> {
    // The launcher spawns us before it records our pid, so a fast build could
    // otherwise reach finish() while the durable record is still `queued`
    // (and Task 3 refuses queued -> succeeded). Wait for the running record.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let record = store.get(job_id).map_err(|_| ())?.ok_or(())?;
        if record.state != JobState::Queued {
            break;
        }
        if Instant::now() >= deadline {
            let _ = store.finish(job_id, JobState::Failed, None, None);
            return Err(());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let record = store.get(job_id).map_err(|_| ())?.ok_or(())?;
    // Security I4: refuse before reading the descriptor or touching the build
    // script. A record that is not `Running`, or that names a different owner
    // on unix, must gain no side effects here (no stdout protocol output).
    if !supervisor_may_execute(&record) {
        eprintln!("supervisor: job is not owned by this process");
        return Err(());
    }
    let directory = job_directory(store, job_id);
    let bytes = fs::read(directory.join("request.json")).map_err(|_| ())?;
    let descriptor: RequestDescriptor = serde_json::from_slice(&bytes).map_err(|_| ())?;
    if descriptor.job_id != job_id || descriptor.project != record.project {
        return Err(());
    }
    // The job owns the exact config that authorized it; never re-read a
    // possibly changed file or trust the supervisor's minimal environment.
    let project = descriptor
        .config
        .projects
        .get(&descriptor.project)
        .ok_or(())?;
    let root = canonical_root(&project.root).map_err(|_| ())?;
    let script = contained_file(&root, &project.build_script).map_err(|_| ())?;
    require_executable(&script).map_err(|_| ())?;

    // Fixed environment: no inherited secrets, including KILN_STATE.
    let environment = build_environment(&root, project).map_err(|_| ())?;
    let mut command = std::process::Command::new(script);
    command.args(&descriptor.arguments);
    command
        .current_dir(&root)
        .env_clear()
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    for (key, value) in &environment {
        command.env(key, value);
    }
    let mut child = command.spawn().map_err(|_| ())?;
    let stdout = child.stdout.take().ok_or(())?;
    let stderr = child.stderr.take().ok_or(())?;
    let log_path = directory.join("build.log");
    let mut log = logs::open_log(&log_path).map_err(|_| ())?;
    // One shared cap for both streams; the sidecar's presence is the durable
    // `cap_reached` flag read back by `job_logs` on every page.
    let cap = LogCap::new(
        MAX_BUILD_LOG_BYTES,
        Some(directory.join("log.truncated")),
        descriptor.values,
    );
    let stderr_cap = cap.clone();
    let stderr_thread = std::thread::spawn(move || {
        let _ = logs::stream_into_log(stderr, &mut log, &stderr_cap);
    });
    let mut stdout_log = logs::open_log(&log_path).map_err(|_| ())?;
    let lines = logs::stream_into_log(stdout, &mut stdout_log, &cap);
    let _ = stderr_thread.join();
    if lines.is_err() {
        let _ = child.kill();
        let _ = child.wait();
        let _ = store.finish(job_id, JobState::Failed, None, None);
        return Err(());
    }
    drop(stdout_log);
    let status = child.wait().map_err(|_| ())?;
    // Success requires the last non-empty stdout line itself to be a valid
    // `finished` event. A `finished` event buried earlier in the stream, or
    // trailing output after it, is ambiguity and must never succeed.
    let stdout_lines = lines.unwrap_or_default();
    let final_event = stdout_lines
        .iter()
        .rev()
        .find(|line| !line.trim().is_empty())
        .and_then(|line| serde_json::from_str::<serde_json::Value>(line).ok());
    let valid_final = final_event.as_ref().is_some_and(|event| {
        event.get("event").and_then(|value| value.as_str()) == Some("finished")
            && event.get("ok").and_then(|value| value.as_bool()) == Some(true)
    });
    match status.code() {
        Some(0) if valid_final => {
            // Task 5: success is durable only after artifacts are copied and
            // the SHA-256 manifest is synced. Collector errors fail the job.
            if set_store_root(&store.root).is_err() {
                let _ = store.finish(
                    job_id,
                    JobState::Failed,
                    Some(0),
                    Some("artifact storage is unavailable".to_owned()),
                );
                return Err(());
            }
            if let Err(error) = collect_artifacts(project, &record) {
                let _ = store.finish(
                    job_id,
                    JobState::Failed,
                    Some(0),
                    Some(format!("artifact collection failed: {}", error.code())),
                );
                return Err(());
            }
            let summary = bounded_summary(final_event.as_ref());
            if let Err(error) = store.finish(job_id, JobState::Succeeded, Some(0), summary) {
                eprintln!("supervisor: finish failed: {}", error.code());
                return Err(());
            }
            Ok(())
        }
        Some(code) => {
            let summary = bounded_summary(final_event.as_ref())
                .or_else(|| Some("build did not finish successfully".to_owned()));
            store
                .finish(job_id, JobState::Failed, Some(code), summary)
                .map_err(|_| ())?;
            Ok(())
        }
        None => {
            store
                .finish(job_id, JobState::Failed, None, None)
                .map_err(|_| ())?;
            Ok(())
        }
    }
}

/// Reads one typed job status, reconciling dead running processes first.
pub fn job_status(store: &JobStore, job_id: &str) -> CliResult<JobStatus> {
    let record = store
        .get(job_id)
        .map_err(error)?
        .ok_or_else(|| CliError::new(JobError::NotFound.code(), JobError::NotFound.to_string()))?;
    if record.state == JobState::Running {
        if let Err(failure) = store.reconcile_running() {
            return Err(error(failure));
        }
    }
    let record = store
        .get(job_id)
        .map_err(error)?
        .ok_or_else(|| CliError::new(JobError::NotFound.code(), JobError::NotFound.to_string()))?;
    let mut status = JobStatus::from(&record);
    redact_summary_with(&cli_secret_values(&record.project), &mut status.summary);
    Ok(status)
}

/// Configured `env.json` values for one project, resolved from the work config
/// without ever turning an unreadable env file into a typed failure. Shared by
/// the `job_logs` and `preflight` CLI boundaries.
pub fn project_secret_values(config: &WorkConfig, project_id: &str) -> Vec<String> {
    let Some(project) = config.projects.get(project_id) else {
        return Vec::new();
    };
    let Ok(root) = canonical_root(&project.root) else {
        return Vec::new();
    };
    configured_secret_values(&root, project).unwrap_or_default()
}

/// Configured values resolved at a CLI read boundary when no work config was
/// handed to the caller (the `job status` / `job logs` / `job cancel` arms).
fn cli_secret_values(project: &str) -> Vec<String> {
    load_work_config()
        .map(|config| project_secret_values(&config, project))
        .unwrap_or_default()
}

/// Redacts configured values from a job's summary before it is returned. The
/// summary is untrusted script text bounded only by length at write time.
fn redact_summary_with(values: &[String], summary: &mut Option<String>) {
    if let Some(text) = summary.as_mut() {
        *text = logs::redact_values(text, values);
    }
}

/// Reads one bounded, redacted page of a job's log.
pub fn job_logs(
    store: &JobStore,
    job_id: &str,
    cursor: Option<u64>,
    limit: Option<usize>,
) -> CliResult<LogPage> {
    let record = store
        .get(job_id)
        .map_err(error)?
        .ok_or_else(|| CliError::new(JobError::NotFound.code(), JobError::NotFound.to_string()))?;
    let directory = job_directory(store, &record.job_id);
    let mut page = logs::read_page(&directory.join("build.log"), cursor.unwrap_or(0), limit)?;
    // The sidecar is written once by the cap path and read on every page, so a
    // client that starts at a later cursor still learns the log was capped.
    page.cap_reached = directory.join("log.truncated").exists();
    logs::redact_page(&mut page, &cli_secret_values(&record.project));
    Ok(page)
}

/// Cancels a job, finishing it only after its process group is gone.
pub fn cancel_job(store: &JobStore, job_id: &str) -> CliResult<JobRecord> {
    let record = store
        .get(job_id)
        .map_err(error)?
        .ok_or_else(|| CliError::new(JobError::NotFound.code(), JobError::NotFound.to_string()))?;
    if record.state.is_terminal() {
        let mut record = record;
        redact_summary_with(&cli_secret_values(&record.project), &mut record.summary);
        return Ok(record);
    }
    #[cfg(not(unix))]
    if record.state == JobState::Running {
        return Err(CliError::new("unsupported", "cancellation is unavailable"));
    }
    #[cfg(unix)]
    if record.state == JobState::Running {
        if let Some(pid) = record.pid {
            send_group_signal(pid, 15);
            let deadline = Instant::now() + CANCEL_GRACE;
            while Instant::now() < deadline && group_is_live(pid) {
                std::thread::sleep(Duration::from_millis(20));
            }
            if group_is_live(pid) {
                send_group_signal(pid, 9);
                let deadline = Instant::now() + Duration::from_secs(2);
                while Instant::now() < deadline && group_is_live(pid) {
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            if group_is_live(pid) {
                return Err(CliError::new(
                    "cancel_unverified",
                    "cancellation is unverified",
                ));
            }
        }
    }
    let mut record = store
        .finish(
            job_id,
            JobState::Cancelled,
            None,
            Some("cancelled".to_owned()),
        )
        .map_err(error)?;
    redact_summary_with(&cli_secret_values(&record.project), &mut record.summary);
    Ok(record)
}

#[cfg(unix)]
fn send_group_signal(pid: u32, signal: i32) {
    // SAFETY: `pid` is the recorded pid of a supervisor spawned with
    // `process_group(0)` and recorded from `child.id()`, so `-pid` addresses
    // that child's process group (OS-assigned pids fit a positive i32, so the
    // negation cannot overflow for such pids). `kill` takes plain integers
    // and dereferences no pointers, so no Rust memory invariant depends on
    // the values passed. A reused pid can at worst signal a group that is no
    // longer the job's — the same exposure any kill by a recorded pid carries.
    unsafe {
        libc_kill(-(pid as i32), signal);
    }
}

#[cfg(unix)]
fn group_is_live(pid: u32) -> bool {
    // `kill(-pgid, 0)` also succeeds while the leader is an unreaped zombie,
    // because the launcher never waits on the detached supervisor. Scan
    // /proc instead: a group is gone only when no non-zombie member remains.
    let target = pid as i32;
    let Ok(entries) = fs::read_dir("/proc") else {
        // Fall back to the signal probe when /proc is unavailable: fail safe
        // by treating a possibly-live group as live.
        // SAFETY: `target` is the same recorded supervisor pid described in
        // `send_group_signal`, negated to address its process group; signal 0
        // probes existence only, and `kill` takes plain integers with no
        // pointers, so no Rust memory invariant depends on the values.
        return unsafe { libc_kill(-target, 0) } == 0;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let Ok(bytes) = fs::read(entry.path().join("stat")) else {
            continue;
        };
        let Ok(text) = String::from_utf8(bytes) else {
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
            return true;
        }
    }
    false
}

#[cfg(unix)]
extern "C" {
    fn kill(pid: i32, signal: i32) -> i32;
}

#[cfg(unix)]
/// # Safety
///
/// Both arguments are forwarded verbatim to `kill(2)`, which takes plain
/// integers and dereferences no pointers, so no argument values can violate
/// a Rust memory invariant. Callers remain responsible for signalling only
/// process groups they intend to target: the call sites pass the negated
/// recorded pid of a supervisor spawned with `process_group(0)` (so the
/// negative pid names its whole group), with signal 15, 9, or 0 (probe).
unsafe fn libc_kill(pid: i32, signal: i32) -> i32 {
    kill(pid, signal)
}

#[cfg(unix)]
fn process_start_ticks(pid: u32) -> Option<u64> {
    let bytes = fs::read(format!("/proc/{pid}/stat")).ok()?;
    if bytes.len() > 4096 {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    let (_, rest) = text.rsplit_once(')')?;
    rest.split_whitespace().nth(19)?.parse().ok()
}

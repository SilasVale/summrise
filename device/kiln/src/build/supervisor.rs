//! The build supervisor: start one detached supervisor for a job, and run its loop.
//!
//! Extracted from `build.rs`. `supervise` stays public for `bin/kiln.rs` and the parent imports
//! `start_supervisor` for `start_build`; the items keep the reach they had through
//! `pub(super)`.

use super::*;

// Must match the store's MAX_SUMMARY_BYTES (jobs.rs): a longer summary would
// make finish() reject a genuinely successful build and reconcile it Unknown.
const MAX_SUMMARY_BYTES: usize = 1024;

pub(super) fn start_supervisor(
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

pub(super) fn write_descriptor(path: &Path, descriptor: &RequestDescriptor) -> CliResult<()> {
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

pub(super) fn current_executable() -> CliResult<PathBuf> {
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
pub(super) fn bounded_summary(value: Option<&serde_json::Value>) -> Option<String> {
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

pub(super) fn supervise_inner(store: &JobStore, job_id: &str) -> Result<(), ()> {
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

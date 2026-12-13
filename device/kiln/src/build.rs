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

mod process;
mod supervisor;

pub use process::cancel_job;
use process::*;
use supervisor::start_supervisor;
pub use supervisor::{start_supervisor_with, supervise, supervisor_may_execute};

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

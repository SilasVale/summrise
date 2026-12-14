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
mod status;
mod supervisor;
mod types;

pub use process::cancel_job;
use process::*;
use status::{cli_secret_values, redact_summary_with};
pub use status::{job_logs, job_status, project_secret_values};
use supervisor::start_supervisor;
pub use supervisor::{start_supervisor_with, supervise, supervisor_may_execute};
pub use types::JobStatus;
use types::{error, job_directory, RequestDescriptor};

// Must match the store's MAX_SUMMARY_BYTES (jobs.rs): a longer summary would
// make finish() reject a genuinely successful build and reconcile it Unknown.
const MAX_SUMMARY_BYTES: usize = 1024;
const MAX_JOBS: u32 = 256;
#[cfg(unix)]
const CANCEL_GRACE: Duration = Duration::from_secs(5);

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

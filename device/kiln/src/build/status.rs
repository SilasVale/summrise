//! Job status, log pages and the secret redaction at the CLI read boundary.
//!
//! Extracted from `build.rs`. The three public readers stay re-exported by the parent (and the
//! crate); the two redaction helpers keep the parent's reach through `pub(super)` because the
//! cancellation and supervisor paths use them.

use super::*;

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
pub(super) fn cli_secret_values(project: &str) -> Vec<String> {
    load_work_config()
        .map(|config| project_secret_values(&config, project))
        .unwrap_or_default()
}

/// Redacts configured values from a job's summary before it is returned. The
/// summary is untrusted script text bounded only by length at write time.
pub(super) fn redact_summary_with(values: &[String], summary: &mut Option<String>) {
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

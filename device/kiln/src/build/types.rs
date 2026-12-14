//! The build's outward types and its small error and path helpers.
//!
//! Extracted from `build.rs`. `JobStatus` stays public (the crate re-exports it); the request
//! descriptor and the two helpers keep the parent's reach through `pub(super)`.

use super::*;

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
pub(crate) struct RequestDescriptor {
    pub(crate) job_id: String,
    pub(crate) project: String,
    pub(crate) arguments: Vec<String>,
    /// The exact work config that authorized this job. Persisted in the
    /// owner-only job directory so the detached supervisor never depends on
    /// the caller's environment or a config that may change before it runs.
    pub(crate) config: WorkConfig,
    /// Configured `env.json` values resolved when this job was authorized, so
    /// the detached supervisor can redact them in the raw log at rest. This
    /// descriptor is written 0600 in the owner-only job directory — the same
    /// protection as `env.json` itself — and these values are never rendered
    /// in an error sentence or any display text. `default` keeps a previously
    /// written descriptor readable without weakening that boundary.
    #[serde(default)]
    pub(crate) values: Vec<String>,
}

pub(super) fn error(error: JobError) -> CliError {
    CliError::new(error.code(), error.to_string())
}

pub(super) fn job_directory(store: &JobStore, job_id: &str) -> PathBuf {
    store.root.join("jobs").join(job_id)
}

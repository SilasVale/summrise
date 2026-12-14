//! The job record's vocabulary: its state, the durable record and the typed failure.
//!
//! Nothing here touches the disk: the store decides, these types say what happened.

use std::fmt;

use serde::{Deserialize, Serialize};

/// The state of one build job.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobState {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Unknown,
}

impl JobState {
    /// Whether this state is final and may no longer change.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Succeeded | Self::Failed | Self::Cancelled | Self::Unknown
        )
    }
}

impl fmt::Display for JobState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Unknown => "unknown",
        })
    }
}

/// One durable build job record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobRecord {
    pub job_id: String,
    pub request_id: String,
    pub project: String,
    pub normalized_args_hash: String,
    pub state: JobState,
    pub created_at: u64,
    pub started_at: Option<u64>,
    pub finished_at: Option<u64>,
    pub exit_code: Option<i32>,
    pub summary: Option<String>,
    pub pid: Option<u32>,
    pub pid_start_ticks: Option<u64>,
}

/// A typed job-store failure.
///
/// The message never contains paths, arguments, or summaries; a job id is
/// opaque and therefore safe to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobError {
    /// Another job currently holds the project lock.
    Busy { job_id: String },
    /// The request id already names a job with different inputs.
    RequestConflict,
    /// The requested job does not exist.
    NotFound,
    /// A stored record is unreadable or inconsistent.
    Corrupt,
    /// The request is malformed or exceeds a bound.
    InvalidRequest,
    /// The requested state change is not allowed.
    InvalidTransition { from: JobState, to: JobState },
    /// The store could not be read or written.
    Io,
}

impl JobError {
    /// A stable, closed identifier for the failure.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Busy { .. } => "busy",
            Self::RequestConflict => "request_conflict",
            Self::NotFound => "not_found",
            Self::Corrupt => "corrupt",
            Self::InvalidRequest => "invalid_request",
            Self::InvalidTransition { .. } => "invalid_transition",
            Self::Io => "io",
        }
    }
}

impl fmt::Display for JobError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy { job_id } => write!(formatter, "project is busy with job {job_id}"),
            Self::RequestConflict => {
                formatter.write_str("request id already names a job with different inputs")
            }
            Self::NotFound => formatter.write_str("job not found"),
            Self::Corrupt => formatter.write_str("job record is unreadable"),
            Self::InvalidRequest => formatter.write_str("invalid job request"),
            Self::InvalidTransition { from, to } => {
                write!(formatter, "invalid job transition from {from} to {to}")
            }
            Self::Io => formatter.write_str("job store is unavailable"),
        }
    }
}

impl std::error::Error for JobError {}

//! Summrise-owned remote compile orchestration.
#![deny(clippy::undocumented_unsafe_blocks)]

pub mod artifacts;
pub mod build;
pub mod cli;
pub mod config;
pub mod envelope;
pub mod jobs;
pub mod logs;
pub mod scripts;

pub use build::{cancel_job, job_logs, job_status, start_build, JobStatus};
pub use cli::{run_projects, CliError, CliResult, ProjectSummary};
pub use config::{ConfigError, DeviceConfig, DeviceProjectPolicy, ProjectConfig, WorkConfig};
pub use jobs::{JobError, JobRecord, JobState, JobStore};
pub use logs::LogPage;
pub use scripts::{run_preflight, Check, CheckStatus, Drift, DriftStatus, PreflightReport};

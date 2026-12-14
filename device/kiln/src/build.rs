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
mod start;
mod status;
mod supervisor;
mod types;

pub use process::cancel_job;
use process::*;
pub use start::{start_build, state_root};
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

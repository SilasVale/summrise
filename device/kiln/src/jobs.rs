//! Durable, idempotent build job records.
//!
//! A job is a directory under `jobs/` holding one atomic `job.json`; the
//! per-project lock under `locks/` serializes builds of one project. Job ids
//! are derived from the request id, so an idempotent retry needs no index.

mod constants;
mod helpers;
mod lock;
mod process;
mod record;
mod store;
mod validation;

use constants::{
    JOBS_DIRECTORY, JOB_ID_DOMAIN, JOB_ID_HASH_BYTES, JOB_ID_LEN, JOB_ID_PREFIX, LOCKS_DIRECTORY,
    LOCK_HANDOFF_GRACE_MS, LOCK_READ_ATTEMPTS, LOCK_READ_DELAY, MAX_ARGS, MAX_ARG_BYTES,
    MAX_LOCK_BYTES, MAX_PROJECT_BYTES, MAX_RECORD_BYTES, MAX_REQUEST_ID_BYTES, MAX_SCANNED_JOBS,
    MAX_SUMMARY_BYTES, RECORD_FILE, TEMPORARY_COUNTER,
};
use helpers::{arguments_hash, job_id_for, now_ms};
use lock::{
    create_private_file, prepare_directory, read_lock_again, read_lock_file, sync_directory,
    write_atomically, LockFile, LockHolder,
};
#[cfg(unix)]
use process::process_start_ticks;
pub use record::{JobError, JobRecord, JobState};
pub use store::JobStore;
use validation::{
    running_is_live, valid_job_id, valid_record, validate_arguments, validate_project,
    validate_request_id, validate_summary,
};

#[cfg(test)]
mod tests;

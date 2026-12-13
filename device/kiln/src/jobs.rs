//! Durable, idempotent build job records.
//!
//! A job is a directory under `jobs/` holding one atomic `job.json`; the
//! per-project lock under `locks/` serializes builds of one project. Job ids
//! are derived from the request id, so an idempotent retry needs no index.

use std::fs;

mod constants;
mod helpers;
mod lock;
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
pub use record::{JobError, JobRecord, JobState};
pub use store::JobStore;
use validation::{
    running_is_live, valid_job_id, valid_record, validate_arguments, validate_project,
    validate_request_id, validate_summary,
};

#[cfg(unix)]
fn process_start_ticks(pid: u32) -> Option<u64> {
    let bytes = fs::read(format!("/proc/{pid}/stat")).ok()?;
    if bytes.len() > 4096 {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    let (_, rest) = text.rsplit_once(')')?;
    // Field 3 (state) is the first token after the parenthesized command; the
    // process start time is field 22.
    rest.split_whitespace().nth(19)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::*;

    /// A record that violates its state invariants is refused by
    /// `write_record` with a typed error, in release builds as well as debug.
    /// The rejected record is never written to disk.
    #[test]
    fn write_record_refuses_an_invariant_violation_without_persisting_it() {
        let root = std::env::temp_dir().join(format!(
            "kiln-write-record-invariant-{}-{}",
            std::process::id(),
            TEMPORARY_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let store = JobStore::open(&root).unwrap();
        let valid = store.create("req-invariant", "alpha", &[]).unwrap();
        assert_eq!(valid.state, JobState::Queued);

        // A queued job carrying a start time violates `valid_record`.
        let invalid = JobRecord {
            started_at: Some(now_ms()),
            ..valid.clone()
        };
        assert!(!valid_record(&invalid));
        assert_eq!(store.write_record(&invalid), Err(JobError::Corrupt));

        // The previously stored valid record is untouched by the refusal.
        assert_eq!(store.get(&valid.job_id).unwrap(), Some(valid));

        // An invalid record that is not already on disk is never persisted.
        let never_written = JobRecord {
            job_id: "j00000000000000000000000000000000".to_owned(),
            ..invalid
        };
        assert!(!valid_record(&never_written));
        assert_eq!(store.write_record(&never_written), Err(JobError::Corrupt));
        assert!(!store.record_path(&never_written.job_id).exists());
        let _ = fs::remove_dir_all(&root);
    }
}

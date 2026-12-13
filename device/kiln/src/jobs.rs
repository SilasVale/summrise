//! Durable, idempotent build job records.
//!
//! A job is a directory under `jobs/` holding one atomic `job.json`; the
//! per-project lock under `locks/` serializes builds of one project. Job ids
//! are derived from the request id, so an idempotent retry needs no index.

use std::fs;
use std::sync::atomic::AtomicU64;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

mod lock;
mod record;
mod store;
mod validation;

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

/// The fixed domain prefix mixed into every deterministic job id.
const JOB_ID_DOMAIN: &[u8] = b"summrise-kiln/job/v1\0";
const JOB_ID_PREFIX: &str = "j";
const JOB_ID_LEN: usize = 33;
const JOB_ID_HASH_BYTES: usize = 16;
const MAX_REQUEST_ID_BYTES: usize = 128;
const MAX_PROJECT_BYTES: usize = 64;
const MAX_ARGS: usize = 64;
const MAX_ARG_BYTES: usize = 512;
const MAX_SUMMARY_BYTES: usize = 1024;
const MAX_RECORD_BYTES: u64 = 64 * 1024;
const MAX_SCANNED_JOBS: usize = 100_000;
const JOBS_DIRECTORY: &str = "jobs";
const LOCKS_DIRECTORY: &str = "locks";
const RECORD_FILE: &str = "job.json";
const LOCK_READ_ATTEMPTS: u32 = 3;
const LOCK_READ_DELAY: Duration = Duration::from_millis(2);
const MAX_LOCK_BYTES: u64 = 4 * 1024;
/// How long a lock naming a not-yet-written record is trusted as a live claim.
const LOCK_HANDOFF_GRACE_MS: u64 = 5_000;

static TEMPORARY_COUNTER: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// The deterministic, opaque job id for one request id.
fn job_id_for(request_id: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(JOB_ID_DOMAIN);
    hasher.update(request_id.as_bytes());
    let digest = hasher.finalize();
    format!("{JOB_ID_PREFIX}{}", hex_lower(&digest[..JOB_ID_HASH_BYTES]))
}

fn arguments_hash(arguments: &[String]) -> String {
    let encoded = serde_json::to_vec(arguments).expect("argument strings always serialize");
    let mut hasher = Sha256::new();
    hasher.update(encoded);
    hex_lower(&hasher.finalize())
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(HEX[(byte >> 4) as usize] as char);
        text.push(HEX[(byte & 0x0f) as usize] as char);
    }
    text
}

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

//! The bounds and names the job store shares: request limits, directory names and lock timing.

use std::sync::atomic::AtomicU64;
use std::time::Duration;

/// The fixed domain prefix mixed into every deterministic job id.
pub(super) const JOB_ID_DOMAIN: &[u8] = b"summrise-kiln/job/v1\0";
pub(super) const JOB_ID_PREFIX: &str = "j";
pub(super) const JOB_ID_LEN: usize = 33;
pub(super) const JOB_ID_HASH_BYTES: usize = 16;
pub(super) const MAX_REQUEST_ID_BYTES: usize = 128;
pub(super) const MAX_PROJECT_BYTES: usize = 64;
pub(super) const MAX_ARGS: usize = 64;
pub(super) const MAX_ARG_BYTES: usize = 512;
pub(super) const MAX_SUMMARY_BYTES: usize = 1024;
pub(super) const MAX_RECORD_BYTES: u64 = 64 * 1024;
pub(super) const MAX_SCANNED_JOBS: usize = 100_000;
pub(super) const JOBS_DIRECTORY: &str = "jobs";
pub(super) const LOCKS_DIRECTORY: &str = "locks";
pub(super) const RECORD_FILE: &str = "job.json";
pub(super) const LOCK_READ_ATTEMPTS: u32 = 3;
pub(super) const LOCK_READ_DELAY: Duration = Duration::from_millis(2);
pub(super) const MAX_LOCK_BYTES: u64 = 4 * 1024;
/// How long a lock naming a not-yet-written record is trusted as a live claim.
pub(super) const LOCK_HANDOFF_GRACE_MS: u64 = 5_000;

pub(super) static TEMPORARY_COUNTER: AtomicU64 = AtomicU64::new(0);

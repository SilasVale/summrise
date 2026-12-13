//! Durable, idempotent build job records.
//!
//! A job is a directory under `jobs/` holding one atomic `job.json`; the
//! per-project lock under `locks/` serializes builds of one project. Job ids
//! are derived from the request id, so an idempotent retry needs no index.

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::AtomicU64;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod record;
mod store;

pub use record::{JobError, JobRecord, JobState};
pub use store::JobStore;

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

/// Whether a project lock names a live job.
enum LockHolder {
    Live(String),
    Stale,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct LockFile {
    job_id: String,
    pid: u32,
    created_at: u64,
}

/// Reads one bounded lock file, or `None` when no lock file exists.
fn read_lock_file(path: &Path) -> Result<Option<Vec<u8>>, JobError> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(JobError::Io),
    };
    if !metadata.is_file() || metadata.len() > MAX_LOCK_BYTES {
        return Err(JobError::Corrupt);
    }
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(JobError::Io),
    }
}

fn read_lock_again(path: &Path) -> Result<Option<LockFile>, JobError> {
    for _ in 0..LOCK_READ_ATTEMPTS {
        std::thread::sleep(LOCK_READ_DELAY);
        let Some(bytes) = read_lock_file(path)? else {
            return Ok(None);
        };
        if let Ok(lock) = serde_json::from_slice::<LockFile>(&bytes) {
            return Ok(Some(lock));
        }
    }
    Ok(None)
}

fn prepare_directory(path: &Path) -> Result<(), JobError> {
    fs::create_dir_all(path).map_err(|_| JobError::Io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(|_| JobError::Io)?;
        let metadata = fs::metadata(path).map_err(|_| JobError::Io)?;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(JobError::Io);
        }
    }
    Ok(())
}

fn create_private_file(path: &Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        options.mode(0o600);
    }
    options.open(path)
}

fn write_atomically(temporary: &Path, destination: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = create_private_file(temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    replace_file(temporary, destination)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        fs::set_permissions(destination, fs::Permissions::from_mode(0o600))?;
    }
    sync_directory(destination)
}

fn replace_file(temporary: &Path, destination: &Path) -> io::Result<()> {
    #[cfg(windows)]
    if destination.exists() {
        // Windows cannot rename over an existing file. Kiln runs on Linux; this
        // keeps the crate usable on a compile-only Windows host.
        fs::remove_file(destination)?;
    }
    fs::rename(temporary, destination)
}

fn sync_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        fs::File::open(parent)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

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

fn validate_request_id(value: &str) -> Result<(), JobError> {
    if value.is_empty()
        || value.len() > MAX_REQUEST_ID_BYTES
        || !value.bytes().all(|byte| (0x20..=0x7e).contains(&byte))
    {
        return Err(JobError::InvalidRequest);
    }
    Ok(())
}

/// The bounded lowercase id shape the work config accepts for a project.
fn valid_project(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_PROJECT_BYTES
        && value != "."
        && value != ".."
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        })
}

fn validate_project(value: &str) -> Result<(), JobError> {
    if valid_project(value) {
        Ok(())
    } else {
        Err(JobError::InvalidRequest)
    }
}

fn validate_arguments(arguments: &[String]) -> Result<(), JobError> {
    if arguments.len() > MAX_ARGS {
        return Err(JobError::InvalidRequest);
    }
    for argument in arguments {
        if argument.len() > MAX_ARG_BYTES || argument.chars().any(char::is_control) {
            return Err(JobError::InvalidRequest);
        }
    }
    Ok(())
}

fn validate_summary(summary: &str) -> Result<(), JobError> {
    if summary.len() > MAX_SUMMARY_BYTES || summary.chars().any(char::is_control) {
        return Err(JobError::InvalidRequest);
    }
    Ok(())
}

fn valid_job_id(job_id: &str) -> bool {
    job_id.len() == JOB_ID_LEN
        && job_id.starts_with(JOB_ID_PREFIX)
        && job_id[1..]
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn valid_record(record: &JobRecord) -> bool {
    validate_request_id(&record.request_id).is_ok()
        && valid_project(&record.project)
        && valid_hash(&record.normalized_args_hash)
        && record.job_id == job_id_for(&record.request_id)
        && (record.pid.is_some() || record.pid_start_ticks.is_none())
        && record.summary.as_deref().is_none_or(|summary| {
            summary.len() <= MAX_SUMMARY_BYTES && !summary.chars().any(char::is_control)
        })
        && match record.state {
            JobState::Queued => {
                record.started_at.is_none()
                    && record.finished_at.is_none()
                    && record.exit_code.is_none()
                    && record.summary.is_none()
                    && record.pid.is_none()
                    && record.pid_start_ticks.is_none()
            }
            JobState::Running => {
                record.started_at.is_some()
                    && record.pid.is_some()
                    && record.finished_at.is_none()
                    && record.exit_code.is_none()
                    && record.summary.is_none()
            }
            JobState::Succeeded | JobState::Failed | JobState::Cancelled | JobState::Unknown => {
                record.finished_at.is_some()
            }
        }
}

#[cfg(unix)]
fn running_is_live(record: &JobRecord) -> bool {
    let (Some(pid), Some(ticks)) = (record.pid, record.pid_start_ticks) else {
        return false;
    };
    process_start_ticks(pid) == Some(ticks)
}

#[cfg(not(unix))]
fn running_is_live(_record: &JobRecord) -> bool {
    false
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

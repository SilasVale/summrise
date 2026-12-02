//! Durable, idempotent build job records.
//!
//! A job is a directory under `jobs/` holding one atomic `job.json`; the
//! per-project lock under `locks/` serializes builds of one project. Job ids
//! are derived from the request id, so an idempotent retry needs no index.

use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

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

/// A durable job store rooted at one owner-only directory.
///
/// Every read-modify-write takes `lock`, so concurrent callers inside one
/// process (the daemon) serialize; cross-process exclusion is the per-project
/// lock file, whose freshness grace covers the window between claiming a lock
/// and writing its record. Clones share the same in-process lock.
#[derive(Clone, Debug)]
pub struct JobStore {
    pub root: PathBuf,
    lock: Arc<Mutex<()>>,
}

impl JobStore {
    /// Opens a store, creating its managed directories owner-only.
    pub fn open(root: impl Into<PathBuf>) -> Result<JobStore, JobError> {
        let store = Self {
            root: root.into(),
            lock: Arc::new(Mutex::new(())),
        };
        prepare_directory(&store.jobs_directory())?;
        prepare_directory(&store.locks_directory())?;
        Ok(store)
    }

    /// Serializes this process's read-modify-write operations.
    fn exclusive(&self) -> MutexGuard<'_, ()> {
        // A panicking caller poisons the lock, but every mutation is written
        // atomically, so the stored data stays consistent and the guard is
        // still safe to reuse.
        self.lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Creates a queued job, or returns the job the same request already names.
    ///
    /// The deterministic id makes a retry idempotent. A request that reuses the
    /// id with a different project or arguments is refused instead of storing a
    /// second meaning for it.
    pub fn create(
        &self,
        request_id: &str,
        project: &str,
        arguments: &[String],
    ) -> Result<JobRecord, JobError> {
        validate_request_id(request_id)?;
        validate_project(project)?;
        validate_arguments(arguments)?;
        let _guard = self.exclusive();
        let normalized_args_hash = arguments_hash(arguments);
        let job_id = job_id_for(request_id);

        if let Some(existing) = self.read_record(&job_id)? {
            if existing.project == project && existing.normalized_args_hash == normalized_args_hash
            {
                return Ok(existing);
            }
            return Err(JobError::RequestConflict);
        }

        self.acquire_lock(&job_id, project)?;
        let record = JobRecord {
            job_id,
            request_id: request_id.to_owned(),
            project: project.to_owned(),
            normalized_args_hash,
            state: JobState::Queued,
            created_at: now_ms(),
            started_at: None,
            finished_at: None,
            exit_code: None,
            summary: None,
            pid: None,
            pid_start_ticks: None,
        };
        if let Err(error) = self.write_record(&record) {
            self.release_lock(project, &record.job_id);
            return Err(error);
        }
        Ok(record)
    }

    /// Looks up the durable job a request id names, using the same
    /// normalized-argument hash as [`JobStore::create`].
    ///
    /// `Ok(Some(record))` means the identical request already has a job;
    /// `Err(RequestConflict)` means the id names different inputs; `Ok(None)`
    /// means the id is unused. Callers use this to return an existing job
    /// before running a fresh preflight on a lost-ack retry.
    pub fn find_request(
        &self,
        request_id: &str,
        project: &str,
        arguments: &[String],
    ) -> Result<Option<JobRecord>, JobError> {
        validate_request_id(request_id)?;
        validate_project(project)?;
        validate_arguments(arguments)?;
        let normalized_args_hash = arguments_hash(arguments);
        let job_id = job_id_for(request_id);
        if let Some(existing) = self.read_record(&job_id)? {
            if existing.project == project && existing.normalized_args_hash == normalized_args_hash
            {
                return Ok(Some(existing));
            }
            return Err(JobError::RequestConflict);
        }
        Ok(None)
    }

    /// Reads one job, or `None` when no such job exists.
    pub fn get(&self, job_id: &str) -> Result<Option<JobRecord>, JobError> {
        self.read_record(job_id)
    }

    /// Reads the job a request id names, recomputing its id.
    pub fn get_by_request(&self, request_id: &str) -> Result<Option<JobRecord>, JobError> {
        if validate_request_id(request_id).is_err() {
            return Ok(None);
        }
        self.read_record(&job_id_for(request_id))
    }

    /// Moves a job to a terminal state without an outcome.
    ///
    /// `running` is reached through [`JobStore::set_running`], which records
    /// the process identity; a queued job may not succeed; a non-terminal
    /// target is refused. The terminal target releases the project lock;
    /// [`JobStore::finish`] is the variant that also records an exit code and
    /// summary.
    pub fn transition(&self, job_id: &str, next: JobState) -> Result<JobRecord, JobError> {
        let _guard = self.exclusive();
        let record = self.get(job_id)?.ok_or(JobError::NotFound)?;
        if record.state == next {
            return Ok(record);
        }
        if !next.is_terminal()
            || record.state.is_terminal()
            || (record.state == JobState::Queued && next == JobState::Succeeded)
        {
            return Err(JobError::InvalidTransition {
                from: record.state,
                to: next,
            });
        }
        let updated = JobRecord {
            state: next,
            finished_at: Some(now_ms()),
            ..record
        };
        self.write_record(&updated)?;
        self.release_lock(&updated.project, &updated.job_id);
        Ok(updated)
    }

    /// Marks a queued job as running under one process identity.
    pub fn set_running(
        &self,
        job_id: &str,
        pid: u32,
        pid_start_ticks: Option<u64>,
    ) -> Result<JobRecord, JobError> {
        if pid == 0 {
            return Err(JobError::InvalidRequest);
        }
        let _guard = self.exclusive();
        let record = self.get(job_id)?.ok_or(JobError::NotFound)?;
        if record.state == JobState::Running {
            return Ok(record);
        }
        if record.state != JobState::Queued {
            return Err(JobError::InvalidTransition {
                from: record.state,
                to: JobState::Running,
            });
        }
        let running = JobRecord {
            state: JobState::Running,
            started_at: Some(now_ms()),
            pid: Some(pid),
            pid_start_ticks,
            ..record
        };
        self.write_record(&running)?;
        Ok(running)
    }

    /// Records a terminal outcome and releases the project lock.
    ///
    /// A queued job may fail or be cancelled, but only a running job may
    /// succeed.
    pub fn finish(
        &self,
        job_id: &str,
        next: JobState,
        exit_code: Option<i32>,
        summary: Option<String>,
    ) -> Result<JobRecord, JobError> {
        let _guard = self.exclusive();
        let record = self.get(job_id)?.ok_or(JobError::NotFound)?;
        if !next.is_terminal() {
            return Err(JobError::InvalidTransition {
                from: record.state,
                to: next,
            });
        }
        if record.state == next {
            return Ok(record);
        }
        if record.state.is_terminal()
            || (record.state == JobState::Queued && next == JobState::Succeeded)
        {
            return Err(JobError::InvalidTransition {
                from: record.state,
                to: next,
            });
        }
        if let Some(summary) = &summary {
            validate_summary(summary)?;
        }
        let finished = JobRecord {
            state: next,
            finished_at: Some(now_ms()),
            exit_code,
            summary,
            ..record
        };
        self.write_record(&finished)?;
        self.release_lock(&finished.project, &finished.job_id);
        Ok(finished)
    }

    /// Marks running jobs whose process is gone as unknown and releases their
    /// locks. Returns the records that changed.
    pub fn reconcile_running(&self) -> Result<Vec<JobRecord>, JobError> {
        let _guard = self.exclusive();
        let entries = fs::read_dir(self.jobs_directory()).map_err(|_| JobError::Io)?;
        let mut changed = Vec::new();
        let mut scanned = 0usize;
        for entry in entries {
            let entry = entry.map_err(|_| JobError::Io)?;
            scanned += 1;
            if scanned > MAX_SCANNED_JOBS {
                return Err(JobError::Io);
            }
            if !entry.file_type().map_err(|_| JobError::Io)?.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let Some(job_id) = name.to_str() else {
                continue;
            };
            let Some(record) = self.read_record(job_id)? else {
                continue;
            };
            if record.state != JobState::Running || running_is_live(&record) {
                continue;
            }
            let unknown = JobRecord {
                state: JobState::Unknown,
                finished_at: Some(now_ms()),
                ..record
            };
            self.write_record(&unknown)?;
            self.release_lock(&unknown.project, &unknown.job_id);
            changed.push(unknown);
        }
        changed.sort_by(|left, right| left.job_id.cmp(&right.job_id));
        Ok(changed)
    }

    fn jobs_directory(&self) -> PathBuf {
        self.root.join(JOBS_DIRECTORY)
    }

    fn locks_directory(&self) -> PathBuf {
        self.root.join(LOCKS_DIRECTORY)
    }

    fn job_directory(&self, job_id: &str) -> PathBuf {
        self.jobs_directory().join(job_id)
    }

    fn record_path(&self, job_id: &str) -> PathBuf {
        self.job_directory(job_id).join(RECORD_FILE)
    }

    fn lock_path(&self, project: &str) -> PathBuf {
        self.locks_directory().join(format!("{project}.lock"))
    }

    fn read_record(&self, job_id: &str) -> Result<Option<JobRecord>, JobError> {
        if !valid_job_id(job_id) {
            return Ok(None);
        }
        let path = self.record_path(job_id);
        let metadata = match fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) if error.kind() == io::ErrorKind::NotADirectory => {
                return Err(JobError::Corrupt)
            }
            Err(_) => return Err(JobError::Io),
        };
        if !metadata.is_file() || metadata.len() > MAX_RECORD_BYTES {
            return Err(JobError::Corrupt);
        }
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) if error.kind() == io::ErrorKind::NotADirectory => {
                return Err(JobError::Corrupt)
            }
            Err(_) => return Err(JobError::Io),
        };
        let record: JobRecord = serde_json::from_slice(&bytes).map_err(|_| JobError::Corrupt)?;
        if record.job_id != job_id || !valid_record(&record) {
            return Err(JobError::Corrupt);
        }
        Ok(Some(record))
    }

    fn write_record(&self, record: &JobRecord) -> Result<(), JobError> {
        // Enforced in release too: an invariant violation must fail closed
        // with a typed error, never panic or persist a malformed record.
        if !valid_record(record) {
            return Err(JobError::Corrupt);
        }
        let directory = self.job_directory(&record.job_id);
        prepare_directory(&directory)?;
        let bytes = serde_json::to_vec(record).map_err(|_| JobError::Io)?;
        let temporary = directory.join(format!(
            ".job.json.{}.{}.tmp",
            std::process::id(),
            TEMPORARY_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let result = write_atomically(&temporary, &self.record_path(&record.job_id), &bytes);
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
            return Err(JobError::Io);
        }
        Ok(())
    }

    fn acquire_lock(&self, job_id: &str, project: &str) -> Result<(), JobError> {
        let path = self.lock_path(project);
        for _ in 0..2 {
            match create_private_file(&path) {
                Ok(mut file) => {
                    let lock = LockFile {
                        job_id: job_id.to_owned(),
                        pid: std::process::id(),
                        created_at: now_ms(),
                    };
                    let written = serde_json::to_vec(&lock)
                        .map_err(|_| JobError::Io)
                        .and_then(|bytes| file.write_all(&bytes).map_err(|_| JobError::Io))
                        .and_then(|()| file.sync_all().map_err(|_| JobError::Io));
                    drop(file);
                    if let Err(error) = written {
                        let _ = fs::remove_file(&path);
                        return Err(error);
                    }
                    if sync_directory(&path).is_err() {
                        let _ = fs::remove_file(&path);
                        return Err(JobError::Io);
                    }
                    return Ok(());
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    match self.lock_holder(&path)? {
                        LockHolder::Live(holder) => {
                            return Err(JobError::Busy { job_id: holder });
                        }
                        LockHolder::Stale => {
                            let _ = fs::remove_file(&path);
                        }
                    }
                }
                Err(_) => return Err(JobError::Io),
            }
        }
        match self.lock_holder(&path)? {
            LockHolder::Live(holder) => Err(JobError::Busy { job_id: holder }),
            LockHolder::Stale => Err(JobError::Io),
        }
    }

    /// Whether a lock names a live job, and which one.
    fn lock_holder(&self, path: &Path) -> Result<LockHolder, JobError> {
        let Some(bytes) = read_lock_file(path)? else {
            return Ok(LockHolder::Stale);
        };
        let lock = match serde_json::from_slice::<LockFile>(&bytes) {
            Ok(lock) => lock,
            Err(_) => {
                // A lock is created empty and its content follows immediately;
                // a concurrent reader may catch that window. Only a lock that
                // stays unreadable is treated as stale.
                match read_lock_again(path)? {
                    Some(lock) => lock,
                    None => return Ok(LockHolder::Stale),
                }
            }
        };
        if !valid_job_id(&lock.job_id) {
            return Ok(LockHolder::Stale);
        }
        match self.get(&lock.job_id)? {
            Some(record) if !record.state.is_terminal() => Ok(LockHolder::Live(record.job_id)),
            Some(_) => Ok(LockHolder::Stale),
            None if now_ms().saturating_sub(lock.created_at) < LOCK_HANDOFF_GRACE_MS => {
                // The holder may be between claiming the lock and writing its
                // record; a fresh lock is a live claim, not a stale one.
                Ok(LockHolder::Live(lock.job_id))
            }
            None => Ok(LockHolder::Stale),
        }
    }

    fn release_lock(&self, project: &str, job_id: &str) {
        let path = self.lock_path(project);
        let Ok(Some(bytes)) = read_lock_file(&path) else {
            return;
        };
        let Ok(lock) = serde_json::from_slice::<LockFile>(&bytes) else {
            return;
        };
        if lock.job_id == job_id {
            let _ = fs::remove_file(&path);
        }
    }
}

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

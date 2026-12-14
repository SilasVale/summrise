//! The durable job store: one owner-only directory of atomic records and per-project locks.
//!
//! Every read-modify-write takes the in-process lock; cross-process exclusion is the per-project
//! lock file, whose freshness grace covers the window between claiming a lock and writing its
//! record. The helpers this impl calls stay in the parent module, so the file layout is the only
//! thing this split changes.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard};

use super::{
    arguments_hash, create_private_file, job_id_for, now_ms, prepare_directory, read_lock_again,
    read_lock_file, running_is_live, sync_directory, valid_job_id, valid_record,
    validate_arguments, validate_project, validate_request_id, validate_summary, write_atomically,
    JobError, JobRecord, JobState, LockFile, LockHolder, JOBS_DIRECTORY, LOCKS_DIRECTORY,
    LOCK_HANDOFF_GRACE_MS, MAX_RECORD_BYTES, MAX_SCANNED_JOBS, RECORD_FILE, TEMPORARY_COUNTER,
};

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

    pub(super) fn record_path(&self, job_id: &str) -> PathBuf {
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

    pub(super) fn write_record(&self, record: &JobRecord) -> Result<(), JobError> {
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

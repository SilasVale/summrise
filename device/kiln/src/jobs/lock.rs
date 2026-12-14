//! The per-project lock file and the private, atomic file helpers the store builds on.
//!
//! A lock names the job that holds it and the process that wrote it; its freshness is decided by
//! whether that process is still live, with a grace window covering the write in between.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{JobError, LOCK_READ_ATTEMPTS, LOCK_READ_DELAY, MAX_LOCK_BYTES};

/// Whether a project lock names a live job.
pub(super) enum LockHolder {
    Live(String),
    Stale,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LockFile {
    pub(super) job_id: String,
    pub(super) pid: u32,
    pub(super) created_at: u64,
}

/// Reads one bounded lock file, or `None` when no lock file exists.
pub(super) fn read_lock_file(path: &Path) -> Result<Option<Vec<u8>>, JobError> {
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

pub(super) fn read_lock_again(path: &Path) -> Result<Option<LockFile>, JobError> {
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

pub(super) fn prepare_directory(path: &Path) -> Result<(), JobError> {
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

pub(super) fn create_private_file(path: &Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        options.mode(0o600);
    }
    options.open(path)
}

pub(super) fn write_atomically(
    temporary: &Path,
    destination: &Path,
    bytes: &[u8],
) -> io::Result<()> {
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

pub(super) fn replace_file(temporary: &Path, destination: &Path) -> io::Result<()> {
    #[cfg(windows)]
    if destination.exists() {
        // Windows cannot rename over an existing file. Kiln runs on Linux; this
        // keeps the crate usable on a compile-only Windows host.
        fs::remove_file(destination)?;
    }
    fs::rename(temporary, destination)
}

pub(super) fn sync_directory(path: &Path) -> io::Result<()> {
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

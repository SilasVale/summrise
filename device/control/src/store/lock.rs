//! The hub control store's single-writer lock: an advisory OS advisory lock on
//! `<control>/control.lock`, taken for the life of the role (released when the handle closes,
//! including on a crash, which is why the file's existence is not the lock).

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

/// Why the control lock could not be taken.
#[derive(Debug)]
pub enum LockError {
    /// Another process (or an earlier role) still holds the lock.
    Locked,
    /// The lock file could not be created or written.
    Io(std::io::Error),
}

impl std::fmt::Display for LockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LockError::Locked => {
                f.write_str("the control store is already open by another process")
            }
            LockError::Io(error) => write!(f, "cannot open the control lock: {error}"),
        }
    }
}

impl std::error::Error for LockError {}

/// The held lock. Dropping it closes the file and releases the OS lock.
pub struct LockGuard {
    _file: File,
}

impl LockGuard {
    /// Take the lock under `control_dir`, creating the directory and lock file when needed.
    pub fn acquire(control_dir: &Path) -> Result<LockGuard, LockError> {
        fs::create_dir_all(control_dir).map_err(LockError::Io)?;
        let path = control_dir.join("control.lock");
        let mut file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(LockError::Io)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => return Err(LockError::Locked),
            Err(fs::TryLockError::Error(error)) => return Err(LockError::Io(error)),
        }
        // The pid is a courtesy for the operator reading a refused second start; a write
        // failure does not fail the open (the OS lock is authoritative).
        let _ = file.set_len(0);
        let _ = writeln!(&mut file, "{}", std::process::id());
        Ok(LockGuard { _file: file })
    }
}

//! The memory capability's store: the type, its data directory and its one lock.
//!
//! Split out of `capabilities::memory` as a pure move; the parent re-exports [`Memory`], and
//! the sibling modules reach its fields and lock helpers through this module.

use std::path::{Path, PathBuf};

/// The device's memory, rooted at one data directory.
pub struct Memory {
    pub(super) path: PathBuf,
    /// One writer at a time, and readers that never overlap a write.
    lock: std::sync::RwLock<()>,
    /// Test-only: one-shot switch that makes the next snapshot fail before it touches the
    /// filesystem. The retry path must be provable on every platform, and "make the data directory
    /// unwritable" is not portable; this is the type's only test seam.
    #[cfg(test)]
    pub(super) snapshot_fault: std::sync::atomic::AtomicBool,
}

impl Memory {
    /// The memory under `data`: the file is `<data>/memory.jsonl`.
    pub fn new(data: &Path) -> Memory {
        Memory {
            path: data.join("memory.jsonl"),
            lock: std::sync::RwLock::new(()),
            #[cfg(test)]
            snapshot_fault: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Make the next snapshot fail, for the test that proves a failed snapshot is logged and retried
    /// instead of failing the operation that preceded it.
    #[cfg(test)]
    pub(super) fn fail_the_next_snapshot(&self) {
        self.snapshot_fault
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// The read side of the lock, with poisoning treated as "the lock is still the lock".
    pub(super) fn reading(&self) -> std::sync::RwLockReadGuard<'_, ()> {
        self.lock
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The write side of the lock. A poisoned lock is still the file's lock: refusing every later
    /// call would turn one panicking reader into a store that can never be repaired.
    pub(super) fn writing(&self) -> std::sync::RwLockWriteGuard<'_, ()> {
        self.lock
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

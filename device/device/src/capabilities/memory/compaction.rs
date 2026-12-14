//! The memory capability's compaction: the journal snapshot that keeps the file bounded.
//!
//! Split out of `capabilities::memory` as a pure move; the parent calls the post-write hook and
//! the tests read the threshold, so both are visible to it.

use std::fs;
use std::io::{self, Write};

use crate::fsutil::create_new_sibling;

use super::{Entry, Memory, MemoryError, Op, Record, COMPACTION_SLACK};

impl Memory {
    /// Rewrite the journal as a snapshot when it has outgrown its tolerance, after the write landed.
    ///
    /// `live` is the number of entries in the view the write just produced, so the count is the one
    /// the caller measured rather than a fresh read. Nothing here is returned: the operation is
    /// already durable, and a failed snapshot is maintenance to retry on the next write, not a
    /// reason to make a caller repeat an append or an update. A failure leaves the old journal in
    /// place, so the next write sees the same over-threshold file and tries again.
    pub(super) fn compact_after_write(&self, live: usize) {
        let outcome = self.count_lines().and_then(|lines| {
            if lines <= compaction_threshold(live) {
                return Ok(());
            }
            let mut entries = Vec::with_capacity(live);
            self.replay_locked(|entry| entries.push(entry))?;
            self.compact(&entries).map_err(MemoryError::Io)
        });
        if let Err(error) = outcome {
            eprintln!(
                "summrise-device: memory compaction failed ({error}); the journal is left in place and the next write retries it"
            );
        }
    }

    /// Replace the journal with `live` — newest first, as replay returns it — through a rename.
    ///
    /// The snapshot is written oldest first, the reverse of the view. First-append order would move
    /// an entry that was updated back to where it was first written and change what a reader sees;
    /// reverse-view order is the order whose replay is exactly this view. Each line is one `append`
    /// with the entry's id, so an id derived for a legacy line becomes a real one on disk.
    ///
    /// The bytes land in a brand-new random sibling (`create_new_sibling`, NEW-8), not a predictable
    /// name, so a file planted in the data directory can never be the one written through. The
    /// rename commits the bytes, and a crash leaves the old journal or the new snapshot, never a
    /// half-written mix. The caller holds the write side.
    pub(super) fn compact(&self, live: &[Entry]) -> io::Result<()> {
        #[cfg(test)]
        if self
            .snapshot_fault
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return Err(io::Error::other("the test made the snapshot fail"));
        }

        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let (temporary, mut file) = create_new_sibling(&self.path)?;
        let write = (|| -> io::Result<()> {
            for entry in live.iter().rev() {
                let record = Record {
                    op: Op::Append,
                    id: Some(entry.id.clone()),
                    entry: Some(entry.clone()),
                };
                let mut line = serde_json::to_string(&record).map_err(io::Error::other)?;
                line.push('\n');
                file.write_all(line.as_bytes())?;
            }
            file.sync_all()
        })();
        if let Err(error) = write {
            drop(file);
            let _ = fs::remove_file(&temporary);
            return Err(error);
        }
        drop(file);
        if let Err(error) = fs::rename(&temporary, &self.path) {
            let _ = fs::remove_file(&temporary);
            return Err(error);
        }
        Ok(())
    }
}

/// The journal line count at which the next write rewrites the file: two lines per live entry (its
/// append and one correction) plus a fixed allowance, so a small store is not rewritten for every
/// edit and a delete-heavy store is re-checked after the view falls below the trigger.
pub(super) fn compaction_threshold(live: usize) -> usize {
    2 * live + COMPACTION_SLACK
}

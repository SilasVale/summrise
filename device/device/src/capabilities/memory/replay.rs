//! The memory capability's replay: the journal walk that produces the live view.
//!
//! Split out of `capabilities::memory` as a pure move; the methods stay on `Memory`, and the
//! write verbs, the query reads and compaction still share the one replay.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

use super::{locate_lines, parse_line, Entry, Memory, MemoryError, Op, Parsed};

impl Memory {
    /// Replay the journal without taking a lock: the caller holds one side of it.
    ///
    /// The write verbs call this under the write side, so liveness, the live count and the write are
    /// one critical section. A lock-taking replay could not be used there: std's `RwLock` is not
    /// reentrant, and taking the read side while holding the write side would deadlock.
    pub(super) fn replay_locked(&self, mut emit: impl FnMut(Entry)) -> Result<(), MemoryError> {
        let mut file = match File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(MemoryError::Io(error)),
        };
        let lines = locate_lines(&mut file)?;
        let mut seen: HashSet<String> = HashSet::new();
        let mut deleted: HashSet<String> = HashSet::new();
        let mut bytes = Vec::new();
        for line in lines.iter().rev() {
            bytes.resize(line.len, 0);
            file.seek(SeekFrom::Start(line.offset))
                .map_err(MemoryError::Io)?;
            file.read_exact(&mut bytes).map_err(MemoryError::Io)?;
            match parse_line(&bytes, line.number, line.occurrence)? {
                Parsed::Record(record) => {
                    let id = record
                        .id
                        .ok_or(MemoryError::Corrupt { line: line.number })?;
                    match record.op {
                        Op::Append | Op::Update => {
                            let mut entry = record
                                .entry
                                .ok_or(MemoryError::Corrupt { line: line.number })?;
                            if seen.contains(&id) || deleted.contains(&id) {
                                continue;
                            }
                            entry.id = id.clone();
                            seen.insert(id);
                            emit(entry);
                        }
                        Op::Delete => {
                            deleted.insert(id);
                        }
                    }
                }
                Parsed::Legacy(entry) => {
                    if seen.contains(&entry.id) || deleted.contains(&entry.id) {
                        continue;
                    }
                    seen.insert(entry.id.clone());
                    emit(entry);
                }
            }
        }
        Ok(())
    }

    /// Replay the journal under the read side of the lock, newest entry first.
    ///
    /// Reverse order is the replay: an update is later in the file than the append it replaces, so
    /// the walk meets the update first and `seen` skips the append. `deleted` remembers tombstones,
    /// which are newer than any line they can name. Both sets hold ids, not entries, so the walk's
    /// memory is the offset table plus the names the journal mentions.
    pub(super) fn replay(&self, emit: impl FnMut(Entry)) -> Result<(), MemoryError> {
        let _reading = self.reading();
        self.replay_locked(emit)
    }

    /// How many entries are live, under the caller's write lock.
    ///
    /// The cap is on the view, not on the lines: a journal may hold more lines than entries because
    /// an update and a delete are lines too.
    pub(super) fn live_count_locked(&self) -> Result<usize, MemoryError> {
        let mut live = 0;
        self.replay_locked(|_| live += 1)?;
        Ok(live)
    }

    /// Whether `id` is live, and how many entries are live, from one replay under the write lock.
    ///
    /// Both answers come from the same view, and asking twice would read the journal twice while
    /// the writer waits. A tombstone newer than an update wins here, which is what keeps an update
    /// from resurrecting a deleted id.
    pub(super) fn liveness_locked(&self, id: &str) -> Result<(bool, usize), MemoryError> {
        let mut named = false;
        let mut live = 0;
        self.replay_locked(|entry| {
            live += 1;
            named |= entry.id == id;
        })?;
        Ok((named, live))
    }
}

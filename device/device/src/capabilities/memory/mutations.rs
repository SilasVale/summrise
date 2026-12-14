//! The memory capability's write verbs: append, update and delete.
//!
//! Split out of `capabilities::memory` as a pure move; the methods stay on `Memory`, and the
//! validation, encoding and journal helpers they call remain in the parent.

use super::{mint_id, Entry, Memory, MemoryError, Op, Record, MAX_ENTRIES};

impl Memory {
    /// Append one entry and return it, id included.
    ///
    /// Validation happens before the write lock and before the serialized line is built where it
    /// can: the tag count and each tag's length first, then the JSON serialization, and finally the
    /// stored line's own length. The cap is on what is written, not on `text.len()`, because tags,
    /// escaping, the id and the journal's envelope are all part of the line.
    pub fn append(&self, text: &str, tags: &[String]) -> Result<Entry, MemoryError> {
        Self::validate(text, tags)?;
        let entry = Entry {
            id: mint_id(),
            text: text.to_owned(),
            tags: tags.to_vec(),
        };
        let line = Self::encode(&Record {
            op: Op::Append,
            id: Some(entry.id.clone()),
            entry: Some(entry.clone()),
        })?;

        // The live count and the write are one critical section: the last slot cannot be taken twice.
        let _writing = self.writing();
        let live = self.live_count_locked()?;
        if live >= MAX_ENTRIES {
            // Append-only means the cap is a refusal, not an eviction of the oldest live entry.
            return Err(MemoryError::Full { max: MAX_ENTRIES });
        }
        self.write_line(&line)?;
        self.compact_after_write(live + 1);
        Ok(entry)
    }

    /// Replace the entry `id` names with `text` and `tags`, and return the entry as written.
    ///
    /// The new version is a line at the end of the journal, not an edit of the old line: the update
    /// is newer than the append it replaces, so the reverse replay emits it at its own position.
    /// Liveness and the write share one critical section, so an update racing a delete either lands
    /// before the tombstone or is refused; it can never resurrect a deleted id.
    pub fn update(&self, id: &str, text: &str, tags: &[String]) -> Result<Entry, MemoryError> {
        Self::validate(text, tags)?;
        let entry = Entry {
            id: id.to_owned(),
            text: text.to_owned(),
            tags: tags.to_vec(),
        };
        let line = Self::encode(&Record {
            op: Op::Update,
            id: Some(entry.id.clone()),
            entry: Some(entry.clone()),
        })?;

        let _writing = self.writing();
        let (named, live) = self.liveness_locked(id)?;
        if !named {
            return Err(MemoryError::NoSuchEntry { id: id.to_owned() });
        }
        self.write_line(&line)?;
        self.compact_after_write(live);
        Ok(entry)
    }

    /// Tombstone `id`: it disappears from every read without a byte of the journal being rewritten.
    ///
    /// A second delete names nothing live, so it is [`MemoryError::NoSuchEntry`] rather than a
    /// silent success: the caller learns its view was already stale, which is the honest answer.
    pub fn delete(&self, id: &str) -> Result<(), MemoryError> {
        let line = Self::encode(&Record {
            op: Op::Delete,
            id: Some(id.to_owned()),
            entry: None,
        })?;

        let _writing = self.writing();
        let (named, live) = self.liveness_locked(id)?;
        if !named {
            return Err(MemoryError::NoSuchEntry { id: id.to_owned() });
        }
        self.write_line(&line)?;
        self.compact_after_write(live - 1);
        Ok(())
    }
}

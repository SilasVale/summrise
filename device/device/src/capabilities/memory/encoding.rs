//! The memory capability's validation and encoding: the shared caps and the journal line.
//!
//! Split out of `capabilities::memory` as a pure move; the write verbs call these, so they
//! stay visible to the parent.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};

use super::{Memory, MemoryError, Record, MAX_ENTRY_BYTES, MAX_TAGS, MAX_TAG_BYTES};

impl Memory {
    /// What `append` and `update` both accept: the same caps, checked in the cheapest order.
    ///
    /// An update that could store what an append refuses would be a way around the caps, so one
    /// predicate is shared rather than copied.
    pub(super) fn validate(text: &str, tags: &[String]) -> Result<(), MemoryError> {
        // The empty check comes first because it is the caller's shape error: the entry has nothing
        // to remember. The tag and size caps are about a payload that was actually given, and a
        // flood of tags cannot turn an empty text into a fact.
        if text.is_empty() {
            return Err(MemoryError::EmptyText);
        }
        if tags.len() > MAX_TAGS {
            return Err(MemoryError::TooManyTags {
                count: tags.len(),
                max: MAX_TAGS,
            });
        }
        if let Some(tag) = tags.iter().find(|tag| tag.len() > MAX_TAG_BYTES) {
            return Err(MemoryError::TagTooLong {
                len: tag.len(),
                max: MAX_TAG_BYTES,
            });
        }

        // A cheap pre-check refuses an obviously oversized payload before serde allocates its
        // escaped form. The authoritative check is the serialized line in `encode`.
        let raw_bytes = text.len() + tags.iter().map(String::len).sum::<usize>();
        if raw_bytes > MAX_ENTRY_BYTES {
            return Err(MemoryError::TooLarge {
                bytes: raw_bytes,
                max: MAX_ENTRY_BYTES,
            });
        }
        Ok(())
    }

    /// Serialize one operation as the line that goes on disk, the cap included.
    ///
    /// The trailing newline is not part of the operation, so it is not counted by the cap.
    pub(super) fn encode(record: &Record) -> Result<String, MemoryError> {
        let mut line = serde_json::to_string(record)
            .map_err(|error| MemoryError::Io(io::Error::new(io::ErrorKind::InvalidData, error)))?;
        if line.len() > MAX_ENTRY_BYTES {
            // A text of quotes or control characters is larger on disk than in memory. The cap is
            // the stored line, so it is checked after serialization; nothing has been written yet.
            return Err(MemoryError::TooLarge {
                bytes: line.len(),
                max: MAX_ENTRY_BYTES,
            });
        }
        line.push('\n');
        Ok(line)
    }

    /// Append one line under the caller's write lock, creating the data directory if needed.
    ///
    /// `append(true)` is the capability's one invariant: an existing byte is never rewritten.
    pub(super) fn write_line(&self, line: &str) -> Result<(), MemoryError> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(MemoryError::Io)?;
        }
        let mut file = OpenOptions::new()
            .append(true)
            .create(true)
            .open(&self.path)
            .map_err(MemoryError::Io)?;
        file.write_all(line.as_bytes()).map_err(MemoryError::Io)?;
        file.flush().map_err(MemoryError::Io)?;
        Ok(())
    }
}

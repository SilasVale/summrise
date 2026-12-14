//! The memory capability's query reads: search, list, export and the journal line count.
//!
//! Split out of `capabilities::memory` as a pure move; the methods stay on `Memory`, so their
//! paths do not change, and the parent imports the line count its compaction checks.

use std::fs;
use std::io::{self, BufRead, BufReader};

use super::{is_blank_line, Entry, Export, Memory, MemoryError, MAX_RESULTS};

impl Memory {
    /// Search entries newest-first, matching `query` case-insensitively over text and tags.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<Entry>, MemoryError> {
        if limit > MAX_RESULTS {
            return Err(MemoryError::LimitTooLarge {
                limit,
                max: MAX_RESULTS,
            });
        }
        if limit == 0 {
            return Ok(Vec::new());
        }

        let needle = query.to_lowercase();
        let mut found = Vec::new();
        self.replay(|entry| {
            if found.len() >= limit {
                return;
            }
            if entry.text.to_lowercase().contains(&needle)
                || entry
                    .tags
                    .iter()
                    .any(|tag| tag.to_lowercase().contains(&needle))
            {
                found.push(entry);
            }
        })?;
        Ok(found)
    }

    /// Enumerate entries, newest first, optionally only those carrying `tag`.
    ///
    /// `search` answers "what do I know about X"; this answers "what do I know". The tag match is
    /// exact and case-insensitive — a substring match would make `ops` list everything tagged
    /// `ops-runbook` — and the limit is the same cap as a search's, because both are a client
    /// reading a list it must render.
    pub fn list(&self, limit: usize, tag: Option<&str>) -> Result<Vec<Entry>, MemoryError> {
        if limit > MAX_RESULTS {
            return Err(MemoryError::LimitTooLarge {
                limit,
                max: MAX_RESULTS,
            });
        }
        if limit == 0 {
            return Ok(Vec::new());
        }

        let wanted = tag.map(str::to_lowercase);
        let mut found = Vec::new();
        self.replay(|entry| {
            if found.len() >= limit {
                return;
            }
            if let Some(wanted) = &wanted {
                if !entry.tags.iter().any(|tag| tag.to_lowercase() == *wanted) {
                    return;
                }
            }
            found.push(entry);
        })?;
        Ok(found)
    }

    /// The live entries as JSONL, cut at a line boundary when they are larger than `max_bytes`.
    ///
    /// The export is what the device remembers, not the journal that stores it: an update appears as
    /// the updated entry and a tombstoned entry is absent. The cap exists because a tool result is a
    /// JSON-RPC frame, not a stream: a store at its 10 000-entry ceiling can be gigabytes, and a
    /// truncated answer says so rather than pretending the store ended.
    pub fn export(&self, max_bytes: usize) -> Result<Export, MemoryError> {
        let mut text = String::new();
        let mut entries = 0;
        let mut total_bytes = 0;
        let mut truncated = false;
        let mut failure = None;
        self.replay(|entry| {
            if failure.is_some() {
                return;
            }
            let mut line = match serde_json::to_string(&entry) {
                Ok(line) => line,
                Err(error) => {
                    failure = Some(MemoryError::Io(io::Error::new(
                        io::ErrorKind::InvalidData,
                        error,
                    )));
                    return;
                }
            };
            line.push('\n');
            total_bytes += line.len();
            // Whole lines only: one line that does not fit ends the export, so a client never has
            // to guess whether the last line was cut in the middle.
            if !truncated && text.len() + line.len() <= max_bytes {
                text.push_str(&line);
                entries += 1;
            } else {
                truncated = true;
            }
        })?;
        if let Some(error) = failure {
            return Err(error);
        }
        Ok(Export {
            text,
            entries,
            truncated,
            total_bytes,
        })
    }

    /// How many operation lines the file holds, streamed so a large journal is not loaded whole.
    ///
    /// Blank lines are not operations, and the byte predicate is shared with the read's forward
    /// pass, so a line cannot be blank to one pass and an operation to the other.
    pub(super) fn count_lines(&self) -> Result<usize, MemoryError> {
        let file = match fs::File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(MemoryError::Io(error)),
        };
        let mut reader = BufReader::new(file);
        let mut line = Vec::new();
        let mut count = 0;
        loop {
            line.clear();
            let read = reader
                .read_until(b'\n', &mut line)
                .map_err(MemoryError::Io)?;
            if read == 0 {
                break;
            }
            if !is_blank_line(&line) {
                count += 1;
            }
        }
        Ok(count)
    }
}

//! The registry's read and write face: the history queries, the live status read and the durable
//! append.

use std::fs;
use std::io::{self, Write as _};

use crate::runs_live::StatusPage;

use super::{
    count_lines, lock, read_newest_first, rotate, Record, Runs, RunsError, HISTORY_FILE,
    MAX_LIST_LIMIT, ROTATED_HISTORY_FILE,
};

impl Runs {
    /// The newest `limit` history rows, across the current file and the rotated one.
    pub fn list(&self, limit: usize) -> Result<Vec<Record>, RunsError> {
        if limit > MAX_LIST_LIMIT {
            return Err(RunsError::LimitTooLarge {
                limit,
                max: MAX_LIST_LIMIT,
            });
        }
        if limit == 0 {
            return Ok(Vec::new());
        }

        let _history = lock(&self.history_lock);
        let mut rows = read_newest_first(&self.data.join(HISTORY_FILE))?;
        if rows.len() < limit {
            rows.extend(read_newest_first(&self.data.join(ROTATED_HISTORY_FILE))?);
        }
        rows.truncate(limit);
        Ok(rows)
    }

    /// One history row by id, or [`RunsError::UnknownRun`].
    pub fn get(&self, id: &str) -> Result<Record, RunsError> {
        let _history = lock(&self.history_lock);
        for path in [
            self.data.join(HISTORY_FILE),
            self.data.join(ROTATED_HISTORY_FILE),
        ] {
            for record in read_newest_first(&path)? {
                if record.id == id {
                    return Ok(record);
                }
            }
        }
        Err(RunsError::UnknownRun)
    }

    /// One bounded view of a live run for this boot, or `None` if no such run was accepted.
    /// Read-only: it never starts, waits on or mutates a run, and it never reads the history file.
    /// The `runs.status` tool is the production caller.
    pub(crate) fn status(&self, id: &str, cursor: u64) -> Option<StatusPage> {
        self.live.page(id, cursor)
    }

    /// Append one row, rotating a full current file out of the way first.
    pub(super) fn append(&self, record: &Record) -> Result<(), RunsError> {
        let _history = lock(&self.history_lock);
        fs::create_dir_all(self.data.as_path()).map_err(RunsError::Io)?;
        let current = self.data.join(HISTORY_FILE);
        if count_lines(&current)? >= self.limits.history_lines {
            rotate(&current, &self.data.join(ROTATED_HISTORY_FILE))?;
        }

        let mut line = serde_json::to_string(record)
            .map_err(|error| RunsError::Io(io::Error::new(io::ErrorKind::InvalidData, error)))?;
        line.push('\n');
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&current)
            .map_err(RunsError::Io)?;
        file.write_all(line.as_bytes()).map_err(RunsError::Io)?;
        file.flush().map_err(RunsError::Io)
    }
}

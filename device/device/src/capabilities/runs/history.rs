//! The history file and the registry's read and write face: the queries, the durable append, and
//! the helpers that read, cap, rotate and record it.

use std::fmt;
use std::fs;
use std::io::{self, Read, Seek, Write as _};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::runs_live::StatusPage;

use super::{
    Record, Runs, RunsError, HISTORY_FILE, HISTORY_READ_BYTES, MAX_LIST_LIMIT, ROTATED_HISTORY_FILE,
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

    /// Read-only observation of one live run for the page's observation stream: the confirmed
    /// state and the newest `max_tail` bytes of retained output. Never starts, waits on or mutates
    /// a run, and never reads the history file.
    pub(crate) fn observe_run(
        &self,
        id: &str,
        max_tail: usize,
    ) -> Option<crate::runs_live::RunObserve> {
        self.live.observe(id, max_tail)
    }

    /// A change watch for the live-run store (accepts, output appends, state changes, removals).
    pub(crate) fn observe_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.live.changes()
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

/// The rows of one history file, newest first.
///
/// A line that does not parse is skipped: a process stopped mid-append can leave a torn final line,
/// and one unreadable row must not make the rest of the history unavailable.
fn read_newest_first(path: &Path) -> Result<Vec<Record>, RunsError> {
    let text = match read_capped(path, HISTORY_READ_BYTES)? {
        Some(text) => text,
        None => return Ok(Vec::new()),
    };
    let mut records: Vec<Record> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    records.reverse();
    Ok(records)
}

/// How many rows a history file holds; an absent file is empty.
///
/// Counted by scanning in chunks rather than by reading the file: this runs before every append, and the
/// file is the one thing in the data directory that grows to megabytes.
fn count_lines(path: &Path) -> Result<usize, RunsError> {
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(RunsError::Io(error)),
    };
    let mut buffer = [0u8; 64 * 1024];
    let mut lines = 0;
    let mut last_byte = b'\n';
    loop {
        let read = file.read(&mut buffer).map_err(RunsError::Io)?;
        if read == 0 {
            break;
        }
        for byte in &buffer[..read] {
            if *byte == b'\n' {
                lines += 1;
            }
            last_byte = *byte;
        }
    }
    // A file whose last line has no newline still holds a row (a crash between the two writes).
    if last_byte != b'\n' {
        lines += 1;
    }
    Ok(lines)
}

/// Read at most `cap` bytes of `path`, starting from the end, and drop the partial first line.
///
/// **THE HISTORY IS APPEND-ONLY AND NEWEST-LAST, SO THE TAIL IS WHAT A READER WANTS.** Reading the whole
/// file put up to `HISTORY_LINES` rows of commands and output into memory on every `list` and `get`; the
/// cap keeps the newest rows, which are the ones the page shows, and a file smaller than the cap reads
/// exactly as before.
pub(super) fn read_capped(path: &Path, cap: u64) -> Result<Option<String>, RunsError> {
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(RunsError::Io(error)),
    };
    let len = file.metadata().map_err(RunsError::Io)?.len();
    let mut text = String::new();
    if len <= cap {
        file.read_to_string(&mut text).map_err(RunsError::Io)?;
        return Ok(Some(text));
    }
    file.seek(io::SeekFrom::Start(len - cap))
        .map_err(RunsError::Io)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(RunsError::Io)?;
    // The first line is a fragment and may start inside a UTF-8 character. Drop its bytes before
    // decoding, while still rejecting invalid UTF-8 in any retained complete line.
    match bytes.iter().position(|byte| *byte == b'\n') {
        Some(at) => {
            bytes.drain(..=at);
        }
        None => bytes.clear(),
    }
    let text = String::from_utf8(bytes)
        .map_err(|error| RunsError::Io(io::Error::new(io::ErrorKind::InvalidData, error)))?;
    Ok(Some(text))
}

/// Move a full current history aside, replacing any older rotated file.
fn rotate(current: &Path, rotated: &Path) -> Result<(), RunsError> {
    if !current.exists() {
        return Ok(());
    }
    match fs::remove_file(rotated) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(RunsError::Io(error)),
    }
    fs::rename(current, rotated).map_err(RunsError::Io)
}

/// Append one event to `<data>/events.jsonl`, best effort: a device that cannot write its event log
/// still returns the result the event would have accompanied.
pub(super) fn record_event(data: &Path, event: &str, id: &str, error: &impl fmt::Display) {
    let line = serde_json::json!({
        "ts_ms": now_ms(),
        "event": event,
        "id": id,
        "error": error.to_string(),
    });
    let mut text = line.to_string();
    text.push('\n');
    if let Ok(mut file) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data.join("events.jsonl"))
    {
        let _ = file.write_all(text.as_bytes());
        let _ = file.flush();
    }
}

/// The device's wall clock, in Unix milliseconds.
pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

/// How long a run took, in milliseconds.
pub(super) fn elapsed_ms(started: Instant) -> u64 {
    started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64
}

/// Lock shared history or capture data, recovering poison instead of panicking.
/// Capture handoff separately inspects poison because recovery alone cannot establish completeness.
pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

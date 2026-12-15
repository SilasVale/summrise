//! The pending journal handle's operations, split out of `runs_pending.rs`.
//!
//! [`PendingLog`] owns the lock around the two files: [`PendingLog::open`] appends one acceptance
//! row, [`PendingLog::close`] the observed disposition, and the read-backs fold both generations
//! newest-wins. The struct, the line format and the error vocabulary stay in the parent.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::json;

use super::{
    bounded_hex, parse_line, poisoned, read_lines, rotate, valid_id, Facts, PendingError,
    PendingFact, PendingLog, PENDING_FILE, PENDING_MAX_BYTES, ROTATED_PENDING_FILE,
};
use crate::runs_exit::ExitDisposition;

impl PendingLog {
    /// The production seam, capped at [`PENDING_MAX_BYTES`].
    pub(crate) fn new(data: &Path) -> Self {
        Self::with_cap(data, PENDING_MAX_BYTES)
    }

    /// Small-cap seam for the bounded-behaviour tests and for fixtures.
    pub(crate) fn with_cap(data: &Path, cap: u64) -> Self {
        Self {
            dir: data.to_path_buf(),
            cap,
            lock: Arc::new(Mutex::new(())),
        }
    }

    fn lock(&self) -> Result<MutexGuard<'_, ()>, PendingError> {
        self.lock.lock().map_err(poisoned)
    }

    fn current(&self) -> PathBuf {
        self.dir.join(PENDING_FILE)
    }

    fn rotated(&self) -> PathBuf {
        self.dir.join(ROTATED_PENDING_FILE)
    }

    /// Fold the rotated generation then the live one. Newest line per id wins.
    fn read_facts(&self) -> Result<Facts, PendingError> {
        let mut facts = Facts::default();
        for path in [self.rotated(), self.current()] {
            for line in read_lines(&path, self.cap)? {
                if let Some((id, state)) = parse_line(&line) {
                    facts.by_id.insert(id, state);
                }
            }
        }
        Ok(facts)
    }

    /// Append one line, rotating first if it would cross the cap. The caller holds the lock.
    fn append_locked(&self, line: String) -> Result<(), PendingError> {
        if line.len() as u64 > self.cap {
            return Err(PendingError::TooLarge);
        }
        let current = self.current();
        let len = match fs::metadata(&current) {
            Ok(meta) => meta.len(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
            Err(error) => return Err(PendingError::Io(error)),
        };
        if len > self.cap {
            return Err(PendingError::TooLarge);
        }
        if len.saturating_add(line.len() as u64) > self.cap {
            rotate(&current, &self.rotated())?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&current)
            .map_err(PendingError::Io)?;
        file.write_all(line.as_bytes()).map_err(PendingError::Io)?;
        file.write_all(b"\n").map_err(PendingError::Io)?;
        file.flush().map_err(PendingError::Io)
    }

    /// Record acceptance. Refuses a malformed id and a duplicate live id. On any error the caller
    /// must refuse the answer, so no accepted id is ever without its durable open row.
    pub(crate) fn open(&self, fact: &PendingFact) -> Result<(), PendingError> {
        let _guard = self.lock()?;
        if !valid_id(&fact.id) {
            return Err(PendingError::InvalidId);
        }
        if self.read_facts()?.is_open(&fact.id) {
            return Err(PendingError::InvalidId);
        }
        let line = json!({
            "k": "open",
            "id": &fact.id,
            "at": fact.started_at_ms,
            "digest": bounded_hex(&fact.request_digest),
        })
        .to_string();
        self.append_locked(line)
    }

    /// Close a live row with an observed disposition. There is no exit code in this line and no
    /// claim of success: an unconfirmed ending closes `interrupted`, not `finished`.
    pub(crate) fn close(&self, id: &str, disposition: ExitDisposition) -> Result<(), PendingError> {
        let _guard = self.lock()?;
        // A stale or unknown id is refused before any shape check or write, so one run's close
        // can never create or overwrite another run's row.
        if !self.read_facts()?.is_open(id) {
            return Err(PendingError::UnknownRun);
        }
        if !valid_id(id) {
            return Err(PendingError::InvalidId);
        }
        let line = json!({ "k": "close", "id": id, "d": disposition.as_str() }).to_string();
        self.append_locked(line)
    }

    /// Ids whose last recorded line is an open acceptance.
    pub(crate) fn open_ids(&self) -> Vec<String> {
        let _guard = match self.lock() {
            Ok(guard) => guard,
            Err(_) => return Vec::new(),
        };
        match self.read_facts() {
            Ok(facts) => facts.open_ids(),
            Err(_) => Vec::new(),
        }
    }

    /// The last recorded closing disposition for `id`, if any. Never an exit code or a verdict.
    pub(crate) fn disposition_of(&self, id: &str) -> Option<ExitDisposition> {
        let _guard = match self.lock() {
            Ok(guard) => guard,
            Err(_) => return None,
        };
        match self.read_facts() {
            Ok(facts) => facts.disposition_of(id),
            Err(_) => None,
        }
    }
}

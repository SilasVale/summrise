//! The hub audit index's one append-only record: `<hub data>/audit.db` through `summrise-record`.
//!
//! The console's `JsonLines` ported with its legacy `audit.jsonl` import dropped (R7: archive
//! only, no import) and its source answer stating the one record it reads: `file = "audit.db"`,
//! `rotations = 0`. Retention prunes the oldest rows under the byte budget, so a flood can shorten
//! history but never split it across files a reader has to stitch together.
//!
//! Reads are synchronous inside the async handlers (the record is one in-process SQLite handle);
//! no reader or writer ever awaits the store's lock.

use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;
use summrise_record::Record;

/// What a reader can prove about the source it reads: name, size, span and the configured cap.
#[derive(Debug, serde::Serialize)]
pub(crate) struct SourceFacts {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) oldest_ts_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) newest_ts_ms: Option<u64>,
    pub(crate) max_bytes: u64,
    /// No older generations exist: one record holds every retained line.
    pub(crate) rotations: usize,
}

/// The three facts a backwards scan states, plus the lines it found.
pub(crate) struct NewestSince {
    pub(crate) lines: Vec<Value>,
    /// How many lines the scan examined, including the one that proved the cut.
    pub(crate) lines_read: usize,
    /// The scan reached the record's first retained line without finding one older than the cut.
    pub(crate) exhausted: bool,
    /// The scan stopped at its line bound before reaching either the cut or the first line.
    pub(crate) bounded: bool,
    /// The oldest line the scan counted, when it counted one.
    pub(crate) oldest_ts_ms: Option<u64>,
}

/// One append-only line record for the hub audit index.
pub(crate) struct Store {
    db: PathBuf,
    record: Record,
    max_bytes: u64,
}

impl Store {
    /// Open `<data>/audit.db`, capped at `max_bytes`.
    pub(crate) fn open(data: &Path, max_bytes: u64) -> io::Result<Store> {
        let db = data.join("audit.db");
        let record = Record::open_file(&db, max_bytes)?;
        Ok(Store {
            db,
            record,
            max_bytes,
        })
    }

    /// The file this reader reads, its stored bytes and the moments its rows span.
    pub(crate) fn source(&self) -> SourceFacts {
        // The record's stored JSON bytes, not the file's length: the budget caps the rows, and
        // SQLite's page overhead puts the file above it. A field named beside `max_bytes` states
        // the quantity that budget governs.
        let bytes = Some(self.record.stored_bytes());
        let (oldest, newest) = self.record.span().unwrap_or((None, None));
        SourceFacts {
            file: Some("audit.db".to_owned()),
            bytes,
            oldest_ts_ms: oldest.map(|ts| ts.max(0) as u64),
            newest_ts_ms: newest.map(|ts| ts.max(0) as u64),
            max_bytes: self.max_bytes,
            rotations: 0,
        }
    }

    /// Append one row. `false` means it was not written (and has been reported to stderr).
    pub(crate) fn append(&self, value: &Value) -> bool {
        let json = value.to_string();
        let ts_ms = value
            .get("ts_ms")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(i64::MAX as u64) as i64;
        match self.record.append(ts_ms, json) {
            Ok(_) => true,
            Err(error) => {
                eprintln!(
                    "summrise-device: could not append to the hub audit index {}: {error}",
                    self.db.display()
                );
                false
            }
        }
    }

    /// Seed many rows in one transaction: the test-only path for scan-bound and retention tests,
    /// where one commit per row would dominate the run. Production appends stay one row per call.
    #[cfg(test)]
    pub(crate) fn append_many(&self, values: &[Value]) -> bool {
        let entries: Vec<(i64, String)> = values
            .iter()
            .map(|value| {
                let ts_ms = value
                    .get("ts_ms")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .min(i64::MAX as u64) as i64;
                (ts_ms, value.to_string())
            })
            .collect();
        self.record.append_many(&entries).is_ok()
    }

    /// The newest `limit` rows, newest first.
    pub(crate) fn newest(&self, limit: usize) -> Vec<Value> {
        if limit == 0 {
            return Vec::new();
        }
        match self.record.newest(limit) {
            Ok(rows) => rows.iter().map(|row| parse(&row.json)).collect(),
            Err(error) => {
                eprintln!(
                    "summrise-device: could not read the hub audit index {}: {error}",
                    self.db.display()
                );
                Vec::new()
            }
        }
    }

    /// The newest `limit` rows that `matches` accepts, newest first.
    ///
    /// The predicate is applied to each row in turn, so another machine's newer traffic cannot push
    /// this machine's rows out of the window.
    pub(crate) fn newest_matching<F>(&self, limit: usize, matches: F) -> Vec<Value>
    where
        F: Fn(&Value) -> bool,
    {
        if limit == 0 {
            return Vec::new();
        }
        let mut lines = Vec::new();
        let mut before = None;
        while lines.len() < limit {
            let (rows, more) = match self.record.window(before, 256) {
                Ok(page) => page,
                Err(error) => {
                    eprintln!(
                        "summrise-device: could not read the hub audit index {}: {error}",
                        self.db.display()
                    );
                    break;
                }
            };
            if rows.is_empty() {
                break;
            }
            let last = rows.last().map(|row| row.seq);
            for row in &rows {
                let Some(value) = parse_opt(&row.json) else {
                    continue;
                };
                if matches(&value) {
                    lines.push(value);
                    if lines.len() == limit {
                        return lines;
                    }
                }
            }
            if !more {
                break;
            }
            before = last;
        }
        lines
    }

    /// Rows at or after `since_ms`, newest first, scanned from the newest retained row.
    ///
    /// The scan stops at the first row older than the cut, at the record's first retained row, or
    /// after `max_lines` rows — whichever comes first. The bound counts **scanned** lines: the
    /// older row that proves the cut is itself a line of the scan, so exactly `max_lines`
    /// in-range rows that are followed by any older retained row exhaust the bound before the cut
    /// can be proved (`bounded = true`, `lines_read = max_lines`).
    pub(crate) fn newest_since(&self, since_ms: u64, max_lines: usize) -> NewestSince {
        let mut lines = Vec::new();
        let mut lines_read = 0;
        let mut bounded = false;
        let mut stopped_on_older = false;
        let mut before = None;
        'scan: loop {
            let (rows, more) = match self.record.window(before, 256) {
                Ok(page) => page,
                Err(error) => {
                    eprintln!(
                        "summrise-device: could not read the hub audit index {}: {error}",
                        self.db.display()
                    );
                    break;
                }
            };
            if rows.is_empty() {
                break;
            }
            let last = rows.last().map(|row| row.seq);
            for row in &rows {
                if lines_read == max_lines {
                    bounded = true;
                    break 'scan;
                }
                lines_read += 1;
                let Some(value) = parse_opt(&row.json) else {
                    continue;
                };
                let older = value
                    .get("ts_ms")
                    .and_then(Value::as_u64)
                    .is_some_and(|ts_ms| ts_ms < since_ms);
                if older {
                    stopped_on_older = true;
                    break 'scan;
                }
                lines.push(value);
            }
            if !more {
                break;
            }
            before = last;
        }
        NewestSince {
            oldest_ts_ms: lines
                .last()
                .and_then(|line| line.get("ts_ms").and_then(Value::as_u64)),
            lines,
            lines_read,
            exhausted: !stopped_on_older && !bounded,
            bounded,
        }
    }
}

fn parse(json: &str) -> Value {
    parse_opt(json).unwrap_or(Value::Null)
}

fn parse_opt(json: &str) -> Option<Value> {
    match serde_json::from_str(json) {
        Ok(value) => Some(value),
        Err(error) => {
            eprintln!("summrise-device: skipping an unreadable hub audit row: {error}");
            None
        }
    }
}

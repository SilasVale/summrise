//! The console's own record: an append-only sequence of JSON lines, kept in SQLite.
//!
//! **ONE ROW PER LINE, ONE SEQUENCE, ONE FILE.** The audit and the denials log used to be text
//! files with one rotated generation; they are now two records (`audit.db`, `denials.db`) opened
//! through `summrise-record`. A line's moment is its `ts_ms`; retention prunes the oldest rows
//! under a byte budget, so a flood can shorten history but can never split it across files a
//! reader has to stitch together.
//!
//! T4b retired the console's J read routes, so this module keeps only the write and legacy-import
//! side; the hub entry reads its own `<hub data>/audit.db` through `summrise-record` directly.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;
use summrise_record::Record;

/// One append-only line record.
pub(crate) struct JsonLines {
    db: PathBuf,
    record: Record,
    append: tokio::sync::Mutex<()>,
}

impl JsonLines {
    /// The record beside `path` (`audit.jsonl` → `audit.db`), capped at `max_bytes`.
    pub(crate) fn new(path: PathBuf, max_bytes: u64) -> JsonLines {
        let db = path.with_extension("db");
        let record = Record::open_file(&db, max_bytes).unwrap_or_else(|error| {
            panic!("the console record {} cannot open: {error}", db.display())
        });
        import_legacy(&record, &db, max_bytes);
        JsonLines {
            db,
            record,
            append: tokio::sync::Mutex::new(()),
        }
    }

    /// Append one line. `false` means the line was not written (and has been reported).
    pub(crate) async fn append<T: Serialize>(&self, entry: &T) -> bool {
        let value = match serde_json::to_value(entry) {
            Ok(value) => value,
            Err(error) => {
                eprintln!("summrise-console: could not serialize a JSONL line: {error}");
                return false;
            }
        };
        let json = value.to_string();
        let ts_ms = value
            .get("ts_ms")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(i64::MAX as u64) as i64;
        let _writing = self.append.lock().await;
        match self.record.append(ts_ms, json) {
            Ok(_) => true,
            Err(error) => {
                eprintln!(
                    "summrise-console: could not append to {}: {error}",
                    self.db.display()
                );
                false
            }
        }
    }
}

/// Import the pre-record files (`audit.jsonl` and its one rotation) once, then mark it done.
///
/// **THE OLD LINES ARE NOT THROWN AWAY.** A console upgraded from the JSONL index still has
/// `audit.jsonl` (and possibly `audit.1.jsonl`) beside the new `audit.db`; the first open reads
/// them, keeps each line's `ts_ms`, and writes one marker in the record's `meta` — so a crash
/// mid-import retries, and a second open does nothing. A record that already has rows is
/// authoritative: the marker says `skipped:record-not-empty` and the files stay on disk.
fn import_legacy(record: &Record, db: &Path, max_bytes: u64) {
    if record.meta("jsonl_import").ok().flatten().is_some() {
        return;
    }
    let current = db.with_extension("jsonl");
    let rotated = db.with_extension("1.jsonl");
    let mut entries: Vec<(i64, String)> = Vec::new();
    for path in [&rotated, &current] {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        for line in text.lines() {
            let Ok(value) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let ts_ms = value
                .get("ts_ms")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                .min(i64::MAX as u64) as i64;
            entries.push((ts_ms, line.to_owned()));
        }
    }
    let marker = if record.last_seq() > 0 {
        json_marker("skipped", "record-not-empty")
    } else if entries.is_empty() {
        json_marker("files", "0")
    } else {
        let _ = max_bytes;
        let imported = entries.len();
        if record.append_many(&entries).is_ok() {
            json_marker("rows", &imported.to_string())
        } else {
            json_marker("error", "append-failed")
        }
    };
    let _ = record.set_meta("jsonl_import", &marker);
}

fn json_marker(key: &str, value: &str) -> String {
    serde_json::json!({
        key: value,
        "at": chrono::Utc::now().to_rfc3339(),
    })
    .to_string()
}

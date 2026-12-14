//! The one-time import of a device's pre-record journal, and the row helpers
//! every reader uses.
//!
//! Split from `lib.rs` by cluster.

use std::io;
use std::path::{Path, PathBuf};

use chrono::DateTime;
use summrise_record::{Record, Row};

use super::Envelope;

pub(super) fn moment_ms(ts: &str) -> i64 {
    DateTime::parse_from_rfc3339(ts)
        .map(|moment| moment.timestamp_millis())
        .unwrap_or(0)
}

pub(super) fn envelope_of(row: &Row) -> io::Result<Envelope> {
    serde_json::from_str(&row.json)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// Import a device's pre-record journal (`*.seg`) once, then mark it done.
///
/// The old rows keep their `seq` and their moment; the marker is written after the rows, so a crash
/// mid-import retries from scratch and a second open does nothing. A record that already has rows
/// is authoritative: the marker says `skipped:record-not-empty` and the segments stay on disk. A
/// torn last line is skipped, not fatal.
pub(super) fn import_legacy(dir: &Path, record: &Record) -> io::Result<()> {
    if record.meta("journal_import")?.is_some() {
        return Ok(());
    }
    let segments = segment_files(dir);
    let marker = if record.last_seq() > 0 {
        serde_json::json!({ "skipped": "record-not-empty" }).to_string()
    } else if segments.is_empty() {
        serde_json::json!({ "files": 0, "rows": 0 }).to_string()
    } else {
        let mut imported = 0u64;
        for path in &segments {
            for envelope in envelopes_in(path) {
                let json = serde_json::to_string(&envelope)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
                record.insert(&Row {
                    seq: envelope.seq,
                    ts_ms: moment_ms(&envelope.ts),
                    json,
                })?;
                imported += 1;
            }
        }
        serde_json::json!({
            "files": segments.len(),
            "rows": imported,
            "at": chrono::Utc::now().to_rfc3339(),
        })
        .to_string()
    };
    record.set_meta("journal_import", &marker)
}

/// The `*.seg` files in `dir`, in journal order.
fn segment_files(dir: &Path) -> Vec<PathBuf> {
    // The pre-record device kept its segments in `journal/`; the record now lives in the data
    // directory itself. An upgrade finds the old rows where they were written.
    let legacy = dir.join("journal");
    let dir = if legacy.is_dir() {
        legacy
    } else {
        dir.to_path_buf()
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|extension| extension.to_str()) == Some("seg"))
        .collect();
    files.sort();
    files
}

/// The envelopes a segment holds, in file order; anything after the first unreadable line is
/// dropped with it, because a torn tail is where the crash was.
fn envelopes_in(path: &Path) -> Vec<Envelope> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .map_while(|line| serde_json::from_str::<Envelope>(line).ok())
        .filter(|envelope| envelope.seq > 0)
        .collect()
}

//! Append-only build logs with bounded, redacted reads.

use std::fs;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

mod page;
mod redact;

pub use self::page::LogPage;
pub(crate) use self::page::{open_log, read_page};
pub use self::redact::{
    is_secret_key, redact_assignments, redact_bare_tokens, redact_json_value, redact_secret_shapes,
    redact_value_or_key, redact_values, SECRET_PREFIXES,
};
pub(crate) use self::redact::{redact, redact_page};

pub(crate) const DEFAULT_LIMIT: usize = 64 * 1024;
pub(crate) const MAX_LIMIT: usize = 256 * 1024;
const MAX_LINE_BYTES: usize = 4 * 1024;
/// Hard cap on a single job's build log. Kept in `logs.rs` (rather than the
/// contract-repair `envelope.rs`) because this branch is based on `ea67b09f`,
/// which predates that file; it is the single source of truth here.
pub(crate) const MAX_BUILD_LOG_BYTES: usize = 8 * 1024 * 1024;
const TRUNCATION_MARKER: &str = "{\"event\":\"log_truncated\",\"cap_bytes\":8388608}";
const MARKER_RESERVE: usize = TRUNCATION_MARKER.len() + 1;

#[derive(Default)]
struct CapState {
    written: usize,
    marker_written: bool,
}

/// Shared cap accounting for the stdout and stderr streams of one job. Both
/// streams append to the same file through independent handles, so the state
/// (and the single-write discipline) is shared behind a mutex.
#[derive(Clone)]
pub(crate) struct LogCap {
    cap: usize,
    state: Arc<Mutex<CapState>>,
    sidecar: Option<Arc<PathBuf>>,
    /// Configured secret values resolved when the job was authorized. Shared
    /// behind an `Arc` so cloning the cap for the stderr stream does not copy
    /// the values into a second heap allocation.
    values: Arc<Vec<String>>,
}

impl LogCap {
    pub(crate) fn new(cap: usize, sidecar: Option<PathBuf>, values: Vec<String>) -> Self {
        Self {
            cap,
            state: Arc::new(Mutex::new(CapState::default())),
            sidecar: sidecar.map(Arc::new),
            values: Arc::new(values),
        }
    }

    /// Appends one redacted, newline-terminated line unless it would exceed
    /// the cap. Once the cap is reached, writes one typed marker line and
    /// never appends content again; `log.truncated` records that fact.
    fn append_line(&self, file: &mut fs::File, bytes: &[u8]) {
        // Value-aware redaction runs first so a short configured secret can
        // never reach the raw file; `redact` then applies the unchanged 4 KiB
        // per-line cut and the pattern chain before anything is counted.
        let valued = redact_values(String::from_utf8_lossy(bytes).as_ref(), &self.values);
        let line = redact(valued.as_bytes()).into_bytes();
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if state.marker_written {
            return;
        }
        let needed = line.len().saturating_add(1).saturating_add(MARKER_RESERVE);
        if state.written.saturating_add(needed) <= self.cap {
            let mut full = line;
            full.push(b'\n');
            // One write keeps concurrent stdout/stderr streams from
            // interleaving fragments of different lines in the shared log.
            let _ = file.write_all(&full);
            let _ = file.flush();
            state.written = state.written.saturating_add(full.len());
        } else {
            let marker = format!("{TRUNCATION_MARKER}\n");
            let _ = file.write_all(marker.as_bytes());
            let _ = file.flush();
            state.written = state.written.saturating_add(marker.len());
            state.marker_written = true;
            if let Some(path) = &self.sidecar {
                // create_new is atomic: presence means "capped", for any page.
                let _ = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(path.as_ref());
            }
        }
    }
}

/// Drains a reader into the log, splitting on newlines and bounding each line.
/// Complete lines are also returned so protocol events can be parsed by the
/// supervisor without re-reading the (possibly redacted) log file.
pub(crate) fn stream_into_log(
    mut reader: impl Read,
    file: &mut fs::File,
    cap: &LogCap,
) -> std::io::Result<Vec<String>> {
    let mut lines = Vec::new();
    let mut pending: Vec<u8> = Vec::with_capacity(MAX_LINE_BYTES + 1);
    let mut buffer = [0u8; 8192];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        for byte in buffer[..read].iter().copied() {
            if byte == b'\n' {
                lines.push(String::from_utf8_lossy(&pending).into_owned());
                cap.append_line(file, &pending);
                pending.clear();
            } else if pending.len() < MAX_LINE_BYTES {
                pending.push(byte);
            }
        }
    }
    if !pending.is_empty() {
        lines.push(String::from_utf8_lossy(&pending).into_owned());
        cap.append_line(file, &pending);
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn temp_log() -> (std::path::PathBuf, fs::File) {
        let path = std::env::temp_dir().join(format!(
            "kiln-logs-unit-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let file = open_log(&path).unwrap();
        (path, file)
    }

    #[test]
    fn capped_append_stops_at_cap_with_exactly_one_marker() {
        let (path, mut file) = temp_log();
        let cap = LogCap::new(256, None, Vec::new());
        for _ in 0..100 {
            cap.append_line(&mut file, "xxxxxxxx".as_bytes());
        }
        drop(file);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.len() <= 256, "file stays at or below the cap");
        let marker = "\"event\":\"log_truncated\"";
        assert_eq!(text.matches(marker).count(), 1, "exactly one marker");
        let position = text.find(marker).unwrap();
        assert!(
            !text[position..].contains("xxxxxxxx"),
            "no content is appended after the marker"
        );
        let _ = fs::remove_file(path);
    }

    #[test]
    fn capped_append_cuts_long_line_before_counting_against_cap() {
        let (path, mut file) = temp_log();
        let cap = LogCap::new(4096 + 64, None, Vec::new());
        cap.append_line(&mut file, "y".repeat(5000).as_bytes());
        drop(file);
        let bytes = fs::read(&path).unwrap();
        assert_eq!(bytes.len(), 4097, "line is cut to 4 KiB plus newline");
        assert!(bytes[..4096].iter().all(|byte| *byte == b'y'));
        assert!(!String::from_utf8_lossy(&bytes).contains("log_truncated"));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn capped_append_creates_sidecar_once_when_cap_reached() {
        let (path, mut file) = temp_log();
        let sidecar = path.with_extension("truncated");
        let cap = LogCap::new(64, Some(sidecar.clone()), Vec::new());
        for _ in 0..20 {
            cap.append_line(&mut file, "zzzzzzzzzz".as_bytes());
        }
        drop(file);
        assert!(sidecar.exists(), "sidecar marks the log as capped");
        let _ = fs::remove_file(path);
        let _ = fs::remove_file(sidecar);
    }

    #[test]
    fn read_page_seeks_to_cursor_without_whole_file_read() {
        let (path, file) = temp_log();
        drop(file);
        let mut text = String::new();
        for index in 0..200 {
            text.push_str(&format!("line-{index:05}\n"));
        }
        fs::write(&path, text).unwrap();
        let cursor = 100 * 11;
        let page = read_page(&path, cursor, Some(64)).unwrap();
        assert_eq!(page.rows.first().map(String::as_str), Some("line-00100"));
        assert_eq!(page.next_cursor, cursor + page.rows.len() as u64 * 11);
        assert!(page.truncated);
        let beyond = read_page(&path, 100_000, None).unwrap();
        assert!(beyond.rows.is_empty());
        assert_eq!(beyond.next_cursor, 100_000);
        let _ = fs::remove_file(path);
    }
}

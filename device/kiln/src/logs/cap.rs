//! The shared log cap: one marker line, one sidecar, and the stream drain.

use std::fs;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use super::redact::{redact, redact_values};
use super::MAX_LINE_BYTES;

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
    pub(super) fn append_line(&self, file: &mut fs::File, bytes: &[u8]) {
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

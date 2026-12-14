//! The bounded log page: its shape, the owner-only open, and the cursor read.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::redact::redact;
use super::{DEFAULT_LIMIT, MAX_LIMIT, MAX_LINE_BYTES};
use crate::cli::{CliError, CliResult};

/// One bounded page of log lines, paired with the byte offset for the next read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogPage {
    pub rows: Vec<String>,
    pub next_cursor: u64,
    pub truncated: bool,
    /// True when the whole log hit its 8 MiB cap. Set on every page from the
    /// job's sidecar, independent of this page's own `truncated` flag.
    pub cap_reached: bool,
}

fn empty_page(cursor: u64) -> LogPage {
    LogPage {
        rows: Vec::new(),
        next_cursor: cursor,
        truncated: false,
        cap_reached: false,
    }
}

/// Opens the append-only log with owner-only permissions.
pub(crate) fn open_log(path: &Path) -> CliResult<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    options.mode(0o600);
    options
        .open(path)
        .map_err(|_| CliError::new("io", "build log is unavailable"))
}

/// Reads one capped page from a byte cursor, returning only complete lines.
/// Memory is O(page): the file is opened, seeked to `cursor`, and only a
/// `limit + one line` window is read — never the whole (possibly 8 MiB) file.
pub(crate) fn read_page(path: &Path, cursor: u64, requested: Option<usize>) -> CliResult<LogPage> {
    let limit = requested.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(empty_page(cursor))
        }
        Err(_) => return Err(CliError::new("io", "build log is unavailable")),
    };
    if file.seek(SeekFrom::Start(cursor)).is_err() {
        return Err(CliError::new("io", "build log is unavailable"));
    }
    let window = (limit + MAX_LINE_BYTES + 1) as u64;
    let mut bytes = Vec::new();
    if file.take(window).read_to_end(&mut bytes).is_err() {
        return Err(CliError::new("io", "build log is unavailable"));
    }
    if bytes.is_empty() {
        return Ok(empty_page(cursor));
    }
    let mut rows = Vec::new();
    let mut consumed = 0usize;
    let mut truncated = false;
    while consumed < bytes.len() {
        let Some(newline) = bytes[consumed..].iter().position(|byte| *byte == b'\n') else {
            truncated = true;
            break;
        };
        let line_bytes = &bytes[consumed..consumed + newline];
        let rendered = redact(line_bytes);
        if !rows.is_empty() && consumed + newline + 1 > limit {
            truncated = true;
            break;
        }
        consumed += newline + 1;
        rows.push(rendered);
    }
    Ok(LogPage {
        rows,
        next_cursor: cursor.saturating_add(consumed as u64),
        truncated,
        cap_reached: false,
    })
}

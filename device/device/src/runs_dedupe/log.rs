//! The bounded, private, file-backed log: its constants, its handle and its file helpers.
//!
//! The handle keeps the newest rows in memory and reaches the two ledger files through the
//! `<data>` path it was loaded from; the helpers below it own the reading, counting, rotation
//! and torn-tail repair those files need.

use std::collections::VecDeque;
use std::fs;
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};

use super::DedupeRow;

/// The append-only ledger in `<data>`. One JSON row per accepted key, oldest first.
pub(crate) const DEDUPE_FILE: &str = "runs-dedupe.jsonl";

/// `<data>/runs-dedupe.1.jsonl`: the full current file moved aside when it reaches the row cap.
pub(crate) const DEDUPE_ROTATED_FILE: &str = "runs-dedupe.1.jsonl";

/// Rows retained in memory and across both files. The oldest row is evicted at this bound.
pub(crate) const DEDUPE_MAX_ROWS: usize = 512;

/// Per-file read cap on load. Both files are bounded by [`DEDUPE_MAX_ROWS`], so 8 MiB is ample.
pub(crate) const DEDUPE_READ_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// The bounded, private, file-backed view of the dedupe rows.
///
/// `rows` is newest-first, mirroring the device's durable history reader. `data` is retained so
/// `push` and `forget` can reach the files without taking a path argument. Only the five fields of
/// [`DedupeRow`] ever reach disk: no raw key, command, argument, environment value or output byte.
pub(crate) struct DedupeLog {
    pub(super) data: PathBuf,
    pub(super) rows: VecDeque<DedupeRow>,
}

/// Read the tail of `path`, at most `cap` bytes, dropping the partial first line. An absent file is
/// `None` rather than an error so a fresh install starts with an empty ledger.
///
/// This mirrors the device's history reader: the files are append-only and newest-last, so the tail
/// holds the rows a replay lookup needs. Dropping the first fragment before decoding means a cut
/// inside a UTF-8 character cannot fail the whole read.
pub(super) fn read_capped_bytes(path: &Path, cap: u64) -> io::Result<Option<Vec<u8>>> {
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let len = file.metadata()?.len();
    let mut bytes = Vec::new();
    if len <= cap {
        file.read_to_end(&mut bytes)?;
        return Ok(Some(bytes));
    }
    file.seek(io::SeekFrom::Start(len - cap))?;
    file.read_to_end(&mut bytes)?;
    if let Some(at) = bytes.iter().position(|byte| *byte == b'\n') {
        bytes.drain(..=at);
    } else {
        bytes.clear();
    }
    Ok(Some(bytes))
}

/// Count rows in an append-only file by scanning newlines. A final line with no newline still
/// counts as a row — it is what a process stopped mid-append leaves behind.
pub(super) fn count_lines(path: &Path) -> io::Result<usize> {
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    let mut buffer = [0u8; 64 * 1024];
    let mut lines = 0;
    let mut last_byte = b'\n';
    loop {
        let read = file.read(&mut buffer)?;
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
    if last_byte != b'\n' {
        lines += 1;
    }
    Ok(lines)
}

/// Whether an append must write a separator first because an existing file's last byte is not a
/// newline. An absent or empty file needs none; a line torn mid-append does. Without this check a
/// new row would concatenate onto the fragment, making both unreadable and silently losing an
/// accept that `push` already reported as successful.
pub(super) fn needs_newline_before_append(path: &Path) -> io::Result<bool> {
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let len = file.metadata()?.len();
    if len == 0 {
        return Ok(false);
    }
    file.seek(io::SeekFrom::Start(len - 1))?;
    let mut byte = [0u8; 1];
    file.read_exact(&mut byte)?;
    Ok(byte[0] != b'\n')
}

/// Move a full current file aside, replacing the previous rotated file. Mirrors the history
/// writer's rotation: the older copy has no value once the newer full file exists.
pub(super) fn rotate(current: &Path, rotated: &Path) -> io::Result<()> {
    if !current.exists() {
        return Ok(());
    }
    match fs::remove_file(rotated) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    fs::rename(current, rotated)
}

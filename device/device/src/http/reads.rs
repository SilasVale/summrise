//! The bounded tail reader: the newest audit lines without a forward read of the file.
//!
//! [`read_audit_tail`] walks backwards in a growing byte window and returns an [`AuditTail`] with
//! the parsed lines and whether older ones exist beyond them. Activity, the panel facts, session
//! evidence and the journal page read the same tail; the router mounts their handlers.

use super::*;

/// The newest `limit` lines of the audit file, and whether older lines exist beyond them.
pub(super) struct AuditTail {
    pub(super) lines: Vec<serde_json::Value>,
    pub(super) truncated: bool,
}

/// Read the audit from the end: the panel shows 200 lines, so a forward read of a 64 MiB file would
/// parse hundreds of thousands of lines and then throw them away.
///
/// A byte window starts at the end and grows until it holds more than `limit` complete nonblank
/// lines (or reaches the start of the file); only then are the last `limit` lines parsed. A window
/// starting within the file omits its first possible fragment. The extra complete line proves a cut.
/// Sparse or blank logs can require reading the full metadata length; this is not a fixed byte cap.
pub(super) fn read_audit_tail(path: &Path, limit: usize) -> io::Result<AuditTail> {
    use std::fs::File;
    use std::io::{Read, Seek, SeekFrom};

    /// One read that holds several hundred short audit lines; the window doubles for longer lines.
    const WINDOW: u64 = 64 * 1024;

    let mut file = match File::open(path) {
        Ok(file) => file,
        // A device that has never audited anything has no file; that is an empty record, not an
        // unreadable one.
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(AuditTail {
                lines: Vec::new(),
                truncated: false,
            })
        }
        Err(error) => return Err(error),
    };
    let length = file.metadata()?.len();
    let mut window = WINDOW;
    let (bytes, start) = loop {
        let start = length.saturating_sub(window);
        let mut bytes = vec![0u8; (length - start) as usize];
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut bytes)?;
        let text = String::from_utf8_lossy(&bytes);
        let complete_nonblank = text
            .lines()
            .skip(usize::from(start != 0))
            .filter(|line| !line.trim().is_empty())
            .count();
        if start == 0 || complete_nonblank > limit {
            break (bytes, start);
        }
        window = window.saturating_mul(2);
    };

    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<&str> = text
        .lines()
        .skip(usize::from(start != 0))
        .filter(|line| !line.trim().is_empty())
        .collect();
    // At nonzero start the loop found an extra complete entry; at byte zero this is the full count.
    let truncated = lines.len() > limit;
    if lines.len() > limit {
        lines.drain(..lines.len() - limit);
    }
    let lines = lines
        .into_iter()
        .map(|line| {
            // The same fallback `Store::tail_events` uses: a corrupt line is shown as text rather
            // than taking the whole record with it. The Timeline ignores it; it has no tool.
            serde_json::from_str(line)
                .unwrap_or_else(|_| serde_json::Value::String(line.to_owned()))
        })
        .collect();

    Ok(AuditTail { lines, truncated })
}

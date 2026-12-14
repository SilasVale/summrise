//! Reading one process's start time, so a lock can tell a live holder from a reused pid.

#[cfg(unix)]
use std::fs;

#[cfg(unix)]
pub(super) fn process_start_ticks(pid: u32) -> Option<u64> {
    let bytes = fs::read(format!("/proc/{pid}/stat")).ok()?;
    if bytes.len() > 4096 {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    let (_, rest) = text.rsplit_once(')')?;
    // Field 3 (state) is the first token after the parenthesized command; the
    // process start time is field 22.
    rest.split_whitespace().nth(19)?.parse().ok()
}

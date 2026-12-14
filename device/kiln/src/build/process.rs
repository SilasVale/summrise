//! Cancelling a job: signal its process group, prove the group is gone, and read a pid's start
//! ticks.
//!
//! Extracted from `build.rs`. `cancel_job` stays public for the crate re-export and the CLI; the
//! helpers keep the parent's reach through `pub(super)`. They are Unix-only.

use super::*;

#[cfg(unix)]
const CANCEL_GRACE: Duration = Duration::from_secs(5);

/// Cancels a job, finishing it only after its process group is gone.
pub fn cancel_job(store: &JobStore, job_id: &str) -> CliResult<JobRecord> {
    let record = store
        .get(job_id)
        .map_err(error)?
        .ok_or_else(|| CliError::new(JobError::NotFound.code(), JobError::NotFound.to_string()))?;
    if record.state.is_terminal() {
        let mut record = record;
        redact_summary_with(&cli_secret_values(&record.project), &mut record.summary);
        return Ok(record);
    }
    #[cfg(not(unix))]
    if record.state == JobState::Running {
        return Err(CliError::new("unsupported", "cancellation is unavailable"));
    }
    #[cfg(unix)]
    if record.state == JobState::Running {
        if let Some(pid) = record.pid {
            send_group_signal(pid, 15);
            let deadline = Instant::now() + CANCEL_GRACE;
            while Instant::now() < deadline && group_is_live(pid) {
                std::thread::sleep(Duration::from_millis(20));
            }
            if group_is_live(pid) {
                send_group_signal(pid, 9);
                let deadline = Instant::now() + Duration::from_secs(2);
                while Instant::now() < deadline && group_is_live(pid) {
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            if group_is_live(pid) {
                return Err(CliError::new(
                    "cancel_unverified",
                    "cancellation is unverified",
                ));
            }
        }
    }
    let mut record = store
        .finish(
            job_id,
            JobState::Cancelled,
            None,
            Some("cancelled".to_owned()),
        )
        .map_err(error)?;
    redact_summary_with(&cli_secret_values(&record.project), &mut record.summary);
    Ok(record)
}

#[cfg(unix)]
pub(super) fn send_group_signal(pid: u32, signal: i32) {
    // SAFETY: `pid` is the recorded pid of a supervisor spawned with
    // `process_group(0)` and recorded from `child.id()`, so `-pid` addresses
    // that child's process group (OS-assigned pids fit a positive i32, so the
    // negation cannot overflow for such pids). `kill` takes plain integers
    // and dereferences no pointers, so no Rust memory invariant depends on
    // the values passed. A reused pid can at worst signal a group that is no
    // longer the job's — the same exposure any kill by a recorded pid carries.
    unsafe {
        libc_kill(-(pid as i32), signal);
    }
}

#[cfg(unix)]
pub(super) fn group_is_live(pid: u32) -> bool {
    // `kill(-pgid, 0)` also succeeds while the leader is an unreaped zombie,
    // because the launcher never waits on the detached supervisor. Scan
    // /proc instead: a group is gone only when no non-zombie member remains.
    let target = pid as i32;
    let Ok(entries) = fs::read_dir("/proc") else {
        // Fall back to the signal probe when /proc is unavailable: fail safe
        // by treating a possibly-live group as live.
        // SAFETY: `target` is the same recorded supervisor pid described in
        // `send_group_signal`, negated to address its process group; signal 0
        // probes existence only, and `kill` takes plain integers with no
        // pointers, so no Rust memory invariant depends on the values.
        return unsafe { libc_kill(-target, 0) } == 0;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let Ok(bytes) = fs::read(entry.path().join("stat")) else {
            continue;
        };
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        let Some((_, rest)) = text.rsplit_once(')') else {
            continue;
        };
        let mut fields = rest.split_whitespace();
        let Some(state) = fields.next() else { continue };
        let Some(pgrp) = fields.nth(1).and_then(|value| value.parse::<i32>().ok()) else {
            continue;
        };
        if pgrp == target && state != "Z" {
            return true;
        }
    }
    false
}

#[cfg(unix)]
extern "C" {
    fn kill(pid: i32, signal: i32) -> i32;
}

#[cfg(unix)]
/// # Safety
///
/// Both arguments are forwarded verbatim to `kill(2)`, which takes plain
/// integers and dereferences no pointers, so no argument values can violate
/// a Rust memory invariant. Callers remain responsible for signalling only
/// process groups they intend to target: the call sites pass the negated
/// recorded pid of a supervisor spawned with `process_group(0)` (so the
/// negative pid names its whole group), with signal 15, 9, or 0 (probe).
unsafe fn libc_kill(pid: i32, signal: i32) -> i32 {
    kill(pid, signal)
}

#[cfg(unix)]
pub(super) fn process_start_ticks(pid: u32) -> Option<u64> {
    let bytes = fs::read(format!("/proc/{pid}/stat")).ok()?;
    if bytes.len() > 4096 {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    let (_, rest) = text.rsplit_once(')')?;
    rest.split_whitespace().nth(19)?.parse().ok()
}

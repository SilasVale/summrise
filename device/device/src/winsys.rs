//! Platform process-tree helpers for the browse broker.
//!
//! The broker starts exactly one browser tree and must cap its memory at 1 GiB with the OS, not
//! with a polling guard. Windows does that with a Job Object (memory limits plus kill-on-close) in
//! `summrise-winsys`; Unix prefers cgroup v2 `memory.max` and falls back to an `RLIMIT_AS` wrapper
//! applied before `exec`, so the browser and every renderer it forks inherit the ceiling.
//!
//! All of this is safe Rust: nothing here declares `unsafe`, the Win32 half lives in the winsys
//! crate, and the Unix half is cgroupfs writes plus a `sh -c 'ulimit -v …' exec` launcher.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use crate::browse::limits::MEMORY_LIMIT_BYTES;

/// The OS handle (or cgroup directory) whose lifetime bounds the browser tree.
pub enum ProcessGuard {
    #[cfg(windows)]
    Job(summrise_winsys::MemoryLimitedJob),
    #[cfg(unix)]
    Cgroup(PathBuf),
    #[cfg(unix)]
    Rlimit,
}

impl ProcessGuard {
    /// Kill the browser now. The job/cgroup also covers descendants the direct child cannot reach.
    pub fn terminate(&self, child: &mut Child) {
        #[cfg(windows)]
        if let Self::Job(job) = self {
            let _ = job.terminate();
        }
        let _ = child.kill();
    }
}

impl Drop for ProcessGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Self::Cgroup(path) = self {
            let _ = fs::remove_dir_all(path);
        }
        // On Windows closing the Job handle is the tree kill; there is nothing else to do here.
    }
}

/// Spawn `exe` with the OS memory ceiling in place and return the child plus its guard.
///
/// `log_path` is (re)created by this function so the rlimit fallback can respawn after a failed
/// cgroup adoption without the caller having to lend a `Stdio` twice.
pub fn spawn_limited(
    exe: &Path,
    args: &[OsString],
    data: &Path,
    log_path: &Path,
) -> io::Result<(Child, ProcessGuard)> {
    #[cfg(windows)]
    {
        let mut command = Command::new(exe);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(stderr(log_path)?);
        let child = command.spawn()?;
        let job =
            summrise_winsys::MemoryLimitedJob::assign(child.id(), MEMORY_LIMIT_BYTES as usize)
                .map_err(|error| {
                    let _ = child.kill();
                    error
                })?;
        Ok((child, ProcessGuard::Job(job)))
    }

    #[cfg(unix)]
    {
        let group = prepare_cgroup(data);
        let mut command = if group.is_some() {
            direct_command(exe, args, stderr(log_path)?)
        } else {
            rlimit_command(exe, args, stderr(log_path)?)
        };
        let mut child = command.spawn()?;
        if let Some(group) = group {
            if fs::write(group.join("cgroup.procs"), child.id().to_string()).is_ok() {
                return Ok((child, ProcessGuard::Cgroup(group)));
            }
            // cgroupfs is best-effort (often read-only for a service account). Kill the unguarded
            // child and respawn under RLIMIT_AS rather than leaving a 1 GiB-unbounded tree behind.
            let _ = child.kill();
            let _ = fs::remove_dir(&group);
        }
        let mut command = rlimit_command(exe, args, stderr(log_path)?);
        let child = command.spawn()?;
        Ok((child, ProcessGuard::Rlimit))
    }
}

fn stderr(path: &Path) -> io::Result<Stdio> {
    Ok(Stdio::from(fs::File::create(path)?))
}

#[cfg(unix)]
fn direct_command(exe: &Path, args: &[OsString], stderr: Stdio) -> Command {
    let mut command = Command::new(exe);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr);
    command
}

/// Wrap the browser in `sh -c 'ulimit -v …; exec "$0" "$@"'`. `exec` keeps the shell from
/// surviving as an extra process, and RLIMIT_AS is inherited by every renderer the browser forks.
#[cfg(unix)]
fn rlimit_command(exe: &Path, args: &[OsString], stderr: Stdio) -> Command {
    let kb = MEMORY_LIMIT_BYTES / 1024;
    let script = format!("ulimit -v {kb} 2>/dev/null || exit 125; exec \"$0\" \"$@\"");
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(script)
        .arg(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr);
    command
}

/// Create a private cgroup v2 leaf under the current cgroup and set `memory.max`.
///
/// Best-effort by design: the design record leaves cgroupfs writability as UNKNOWN for the target
/// Linux builds, so any failure here returns `None` and the caller uses the rlimit fallback.
#[cfg(unix)]
fn prepare_cgroup(data: &Path) -> Option<PathBuf> {
    let self_cgroup = fs::read_to_string("/proc/self/cgroup").ok()?;
    let relative = self_cgroup
        .lines()
        .find_map(|line| line.strip_prefix("0::"))?;
    let root = PathBuf::from("/sys/fs/cgroup").join(relative.trim_start_matches('/'));
    if !root.is_dir() {
        return None;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let group = root.join(format!("summrise-browse-{}-{stamp}", std::process::id()));
    fs::create_dir(&group).ok()?;
    if fs::write(group.join("memory.max"), MEMORY_LIMIT_BYTES.to_string()).is_err() {
        let _ = fs::remove_dir(&group);
        return None;
    }
    // Keep `data` in the signature: the broker's data directory is where a supervisor would look
    // for this cgroup's name when it has to clean up after a hard broker kill.
    let _ = data;
    Some(group)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn browse_rlimit_wrapper_uses_sh_exec_with_a_1gib_address_space() {
        let command = rlimit_command(
            Path::new("/opt/browser/chrome-headless-shell"),
            &[OsString::from("--headless")],
            Stdio::null(),
        );
        assert_eq!(command.get_program(), "sh");
        let args: Vec<String> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args[0], "-c");
        assert!(args[1].contains("ulimit -v 1048576"));
        assert!(args[1].contains("exec \"$0\" \"$@\""));
        assert_eq!(args[2], "/opt/browser/chrome-headless-shell");
        assert_eq!(args[3], "--headless");
    }

    #[test]
    fn browse_rlimit_limit_is_one_gib() {
        assert_eq!(MEMORY_LIMIT_BYTES, 1024 * 1024 * 1024);
    }
}

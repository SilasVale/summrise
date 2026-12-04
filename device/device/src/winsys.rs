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

#[cfg(unix)]
use nix::sys::signal::{kill, Signal};
#[cfg(unix)]
use nix::unistd::Pid;

/// The dev escape hatch: never set in a shipped service, and only an explicit opt-in may accept
/// an unmeasured browser tree.
const ALLOW_UNLIMITED_ENV: &str = "SUMMRISE_BROWSE_ALLOW_UNLIMITED";
const MEMORY_LIMIT_UNAVAILABLE: &str = "browse memory limit unavailable";

/// A typed-enough predicate for the broker's 503 `browser_memory_limit` mapping.
pub fn is_memory_limit_error(error: &io::Error) -> bool {
    error.to_string().contains(MEMORY_LIMIT_UNAVAILABLE)
}

fn memory_limit_error(reason: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("{MEMORY_LIMIT_UNAVAILABLE}: {reason}"),
    )
}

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
        #[cfg(unix)]
        if let Self::Cgroup(path) = self {
            kill_cgroup(path);
        }
        let _ = child.kill();
    }
}

impl Drop for ProcessGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Self::Cgroup(path) = self {
            // A populated cgroup cannot be removed; kill its whole tree first.
            kill_cgroup(path);
            let _ = fs::remove_dir_all(path);
        }
        // On Windows closing the Job handle is the tree kill; there is nothing else to do here.
    }
}

/// Kill every process in a cgroup, not just the browser parent that Chrome spawned.
#[cfg(unix)]
fn kill_cgroup(path: &Path) {
    if fs::write(path.join("cgroup.kill"), "1").is_ok() {
        return;
    }
    // Kernels without cgroup.kill: signal the recorded pids, TERM then KILL.
    let Ok(procs) = fs::read_to_string(path.join("cgroup.procs")) else {
        return;
    };
    let pids = procs
        .lines()
        .filter_map(|line| line.trim().parse::<i32>().ok())
        .collect::<Vec<_>>();
    for signal in [Signal::SIGTERM, Signal::SIGKILL] {
        for pid in &pids {
            let _ = kill(Pid::from_raw(*pid), signal);
        }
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
        let allow_unlimited = std::env::var(ALLOW_UNLIMITED_ENV).ok().as_deref() == Some("1");
        spawn_limited_with(exe, args, data, log_path, allow_unlimited, prepare_cgroup)
    }
}

/// The seam the fail-closed test injects a cgroup failure through. `prepare` is never called on a
/// machine that cannot enforce the ceiling unless the explicit dev flag is set.
#[cfg(unix)]
fn spawn_limited_with<F>(
    exe: &Path,
    args: &[OsString],
    data: &Path,
    log_path: &Path,
    allow_unlimited: bool,
    prepare: F,
) -> io::Result<(Child, ProcessGuard)>
where
    F: FnOnce(&Path) -> io::Result<PathBuf>,
{
    let group = match prepare(data) {
        Ok(group) => Some(group),
        Err(error) if allow_unlimited => {
            eprintln!("browse: cgroup unavailable ({error}); {ALLOW_UNLIMITED_ENV}=1 accepted");
            None
        }
        Err(error) => return Err(memory_limit_error(&error.to_string())),
    };
    if group.is_some() {
        let mut child = direct_command(exe, args, stderr(log_path)?).spawn()?;
        let group = group.expect("the group was just checked");
        if fs::write(group.join("cgroup.procs"), child.id().to_string()).is_ok() {
            return Ok((child, ProcessGuard::Cgroup(group)));
        }
        // No unmeasured browser: kill the unguarded child. Only the explicit dev flag may fall
        // back to the weaker RLIMIT_AS wrapper.
        let _ = child.kill();
        let _ = fs::remove_dir(&group);
        if !allow_unlimited {
            return Err(memory_limit_error("cgroup.procs could not be written"));
        }
    }
    let child = rlimit_command(exe, args, stderr(log_path)?).spawn()?;
    Ok((child, ProcessGuard::Rlimit))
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
/// Fail closed by design: a failure is an error the caller must either surface as 503 or, with an
/// explicit dev flag, downgrade to the weaker RLIMIT_AS wrapper. It is never a silent fallback.
#[cfg(unix)]
fn prepare_cgroup(data: &Path) -> io::Result<PathBuf> {
    let self_cgroup = fs::read_to_string("/proc/self/cgroup")
        .map_err(|error| memory_limit_error(&format!("cannot read /proc/self/cgroup: {error}")))?;
    let relative = self_cgroup
        .lines()
        .find_map(|line| line.strip_prefix("0::"))
        .ok_or_else(|| memory_limit_error("no cgroup v2 path in /proc/self/cgroup"))?;
    let root = PathBuf::from("/sys/fs/cgroup").join(relative.trim_start_matches('/'));
    if !root.is_dir() {
        return Err(memory_limit_error("the cgroup v2 root is not a directory"));
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let group = root.join(format!("summrise-browse-{}-{stamp}", std::process::id()));
    fs::create_dir(&group)
        .map_err(|error| memory_limit_error(&format!("cannot create cgroup: {error}")))?;
    if let Err(error) = fs::write(group.join("memory.max"), MEMORY_LIMIT_BYTES.to_string()) {
        let _ = fs::remove_dir(&group);
        return Err(memory_limit_error(&format!(
            "cannot set memory.max: {error}"
        )));
    }
    // Keep `data` in the signature: the broker's data directory is where a supervisor would look
    // for this cgroup's name when it has to clean up after a hard broker kill.
    let _ = data;
    Ok(group)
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

    #[test]
    fn browse_cgroup_failure_is_fail_closed_with_an_injected_error() {
        let dir = std::env::temp_dir().join(format!(
            "summrise-cgroup-fail-closed-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).expect("the test data directory is created");
        let log = dir.join("chrome.stderr");
        let marker = dir.join("spawned");
        let args = vec![
            OsString::from("-c"),
            OsString::from(format!("touch {}", marker.display())),
        ];
        let error = spawn_limited_with(Path::new("/bin/sh"), &args, &dir, &log, false, |_| {
            Err(io::Error::other("injected cgroup failure"))
        })
        .err()
        .expect("no unmeasured browser is spawned");
        assert!(is_memory_limit_error(&error));
        assert!(!marker.exists(), "the browser was never started");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn browse_cgroup_failure_with_the_dev_flag_uses_the_rlimit_wrapper() {
        let dir = std::env::temp_dir().join(format!(
            "summrise-cgroup-dev-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).expect("the test data directory is created");
        let log = dir.join("chrome.stderr");
        let (mut child, guard) =
            spawn_limited_with(Path::new("/bin/true"), &[], &dir, &log, true, |_| {
                Err(io::Error::other("injected cgroup failure"))
            })
            .expect("the explicit dev flag allows the weaker wrapper");
        assert!(matches!(guard, ProcessGuard::Rlimit));
        assert!(child.wait().expect("the child is reaped").success());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn browse_cgroup_terminate_kills_the_whole_tree_before_removal() {
        let dir = std::env::temp_dir().join(format!(
            "summrise-cgroup-kill-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).expect("the fake cgroup is created");
        kill_cgroup(&dir);
        assert_eq!(
            fs::read_to_string(dir.join("cgroup.kill")).expect("cgroup.kill was written"),
            "1"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}

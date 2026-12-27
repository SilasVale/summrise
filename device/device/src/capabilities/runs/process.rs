//! The child-process seam: the platform shell, the process tree a timeout kills, and the
//! best-effort kill and reap of a shared child slot.
//!
//! **Unix** puts the child at the head of its own process group (`process_group(0)`), and a
//! timeout/cancel sends `SIGKILL` to the group and the child.
//!
//! **Windows** gives each run a Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. The child is
//! created suspended, assigned to the job before it can execute, and only then resumed, so a
//! grandchild can never be created outside the job while the assignment is in flight. A
//! timeout/cancel calls `TerminateJobObject` and closes the last handle; no `taskkill` process is
//! created. `std::process::Child` has no primary-thread handle, so the suspended child's initial
//! thread is found by pid through `resume_suspended_process`; see `summrise-winsys`.
//!
//! The direct `child.kill()` remains on every platform as a fallback; the tree kill is the group
//! signal on Unix and the job on Windows.

#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::process::{Child, Command};

use super::lock;
use super::worker::ChildSlot;

/// The platform shell that `shell: true` runs, as a command that will parse the whole line.
pub(super) fn platform_shell(line: &str) -> Command {
    #[cfg(unix)]
    {
        let mut command = Command::new("sh");
        command.args(["-c", line]);
        command
    }
    #[cfg(windows)]
    {
        let mut command = Command::new("cmd");
        command.args(["/C", line]);
        command
    }
    #[cfg(not(any(unix, windows)))]
    {
        let mut command = Command::new(line);
        command
    }
}

/// The OS handle that owns a run's process tree beyond the direct child.
///
/// Unix needs no extra handle: the child leads its own process group and its pid names the group.
/// Windows owns a [`summrise_winsys::KillOnCloseJob`]; dropping it closes the last handle, which
/// kills every process still in the job.
pub(super) struct ProcessTree {
    #[cfg(windows)]
    job: summrise_winsys::KillOnCloseJob,
}

#[cfg(windows)]
impl ProcessTree {
    /// End every process in the tree now.
    fn terminate(&self) {
        let _ = self.job.terminate();
    }
}

/// Start `command` under the platform's tree ownership and return its pid, the direct child, and
/// the tree handle.
///
/// Windows creates the job first, starts the child suspended, assigns it to the job, and resumes
/// it. A child that cannot be assigned to its job is killed and the error returned rather than
/// run unowned. Unix only puts the child at the head of a new process group.
pub(super) fn spawn_in_tree(command: &mut Command) -> std::io::Result<(u32, Child, ProcessTree)> {
    #[cfg(unix)]
    {
        // Safe, stable `std` API: the child becomes the leader of a new group whose id is its pid.
        command.process_group(0);
        let child = command.spawn()?;
        let pid = child.id();
        Ok((pid, child, ProcessTree {}))
    }
    #[cfg(windows)]
    {
        // `CREATE_SUSPENDED`: the process exists but no code runs until the job assignment has
        // answered and the initial thread is resumed. `CREATE_NO_WINDOW`: the app normally runs
        // under the service, where there is no desktop; a `--enroll` or a debugging run from a
        // console session would otherwise flash a console window for every run.
        const CREATE_SUSPENDED: u32 = 0x0000_0004;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let job = summrise_winsys::KillOnCloseJob::create()?;
        command.creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW);
        let mut child = command.spawn()?;
        let pid = child.id();
        if let Err(error) = job.assign_process(pid) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        if let Err(error) = summrise_winsys::resume_suspended_process(pid) {
            let _ = job.terminate();
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        Ok((pid, child, ProcessTree { job }))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let child = command.spawn()?;
        let pid = child.id();
        Ok((pid, child, ProcessTree {}))
    }
}

/// Kill the child's process tree and the child itself; both calls are best-effort.
fn kill_group(pid: u32, child: &mut Child, tree: &ProcessTree) {
    #[cfg(unix)]
    {
        // pid 0 means "this process group" to kill(2); pid 1 is init. Neither is a run we started.
        if pid > 1 {
            let group = nix::unistd::Pid::from_raw(pid as i32);
            let _ = nix::sys::signal::killpg(group, nix::sys::signal::Signal::SIGKILL);
            let _ = nix::sys::signal::kill(group, nix::sys::signal::Signal::SIGKILL);
        }
        let _ = tree;
    }
    #[cfg(windows)]
    {
        // The job is the tree kill; the direct kill below is the fallback for the direct child
        // when the job could not reach it (for example, a process that already left the job).
        let _ = pid;
        tree.terminate();
    }
    #[cfg(not(any(unix, windows)))]
    let _ = (pid, tree);

    let _ = child.kill();
}

/// Kill and reap the child behind a shared slot. The reaped `Child` stays in the slot on purpose:
/// a worker that polls it next observes the cached status and ends promptly instead of waiting for
/// its own deadline. Callers that will not hand the child to a worker take it out explicitly.
pub(super) fn kill_and_reap(slot: &ChildSlot) {
    let mut guard = lock(slot);
    if let Some((pid, child, tree)) = guard.as_mut() {
        kill_group(*pid, child, tree);
        let _ = child.wait();
    }
}

//! The child-process seam: the platform shell, the process group a timeout kills, and the
//! best-effort kill and reap of a shared child slot.

#[cfg(windows)]
use std::process::Stdio;
use std::process::{Child, Command};

#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(windows)]
use std::os::windows::process::CommandExt;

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

/// Put the child in its own process group, so a timeout can reach more than the direct child.
pub(super) fn configure_process_group(command: &mut Command) {
    #[cfg(unix)]
    {
        // Safe, stable `std` API: the child becomes the leader of a new group whose id is its pid.
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = command;
    }
}

/// Kill the child's process group and the child itself; both calls are best-effort.
fn kill_group(pid: u32, child: &mut Child) {
    #[cfg(unix)]
    {
        // pid 0 means "this process group" to kill(2); pid 1 is init. Neither is a run we started.
        if pid > 1 {
            let group = nix::unistd::Pid::from_raw(pid as i32);
            let _ = nix::sys::signal::killpg(group, nix::sys::signal::Signal::SIGKILL);
            let _ = nix::sys::signal::kill(group, nix::sys::signal::Signal::SIGKILL);
        }
    }
    #[cfg(windows)]
    {
        // A new Windows process group does not give a kill-tree; `taskkill /T` is the platform's
        // own answer. The direct kill below is the fallback when the process already ended.
        // `CREATE_NO_WINDOW`: the app normally runs under the service, where there is no desktop, but a
        // `--enroll` or a debugging run from a console session would otherwise flash a taskkill window
        // for every timed-out run.
        let mut command = Command::new("taskkill");
        command.args(["/F", "/T", "/PID", &pid.to_string()]);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
        let _ = command.status();
    }
    #[cfg(not(any(unix, windows)))]
    let _ = pid;

    let _ = child.kill();
}

/// Kill and reap the child behind a shared slot. The reaped `Child` stays in the slot on purpose:
/// a worker that polls it next observes the cached status and ends promptly instead of waiting for
/// its own deadline. Callers that will not hand the child to a worker take it out explicitly.
pub(super) fn kill_and_reap(slot: &ChildSlot) {
    let mut guard = lock(slot);
    if let Some((pid, child)) = guard.as_mut() {
        kill_group(*pid, child);
        let _ = child.wait();
    }
}

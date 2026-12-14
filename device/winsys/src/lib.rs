//! The Windows calls the safe crates cannot make.
//!
//! The device app and the launcher are `#![forbid(unsafe_code)]`. That is the right rule for the
//! code that decides what a grant permits, but three questions a device must answer — "what is
//! running on this machine", "end that process", and "make sure this child cannot outlive me" —
//! have no safe Rust answer without a dependency this project does not want to carry. This crate is
//! the small unsafe surface, with the error mapped to `io::Error` so the caller never sees a `BOOL`.
//!
//! Memory comes from `K32GetProcessMemoryInfo`'s working-set figure. A process this crate cannot
//! open (a protected process, or one that exited between the snapshot and the open) reports `0`
//! rather than failing the list: "I could not read its memory" and "it uses none" are different
//! facts, but a list that refuses to render because one process is protected is useless.
//!
//! The ownership call is [`KillOnCloseJob`]: a Job Object the kernel empties when the app's last
//! handle to it closes, including when the app is terminated without running a destructor.

#![cfg(windows)]
#![allow(unsafe_code)]
// Every unsafe block below documents the Win32 invariant it relies on; keep it that way.
#![deny(clippy::undocumented_unsafe_blocks)]

mod host;
mod job;
mod process;
mod screen;

pub use host::{
    cpu_percent, host_facts, session_of_process, HostFacts, Session, Volume, CPU_SAMPLE_MS,
};
pub use job::{KillOnCloseJob, MemoryLimitedJob};
pub use process::{processes, terminate, Process};
pub use screen::{
    attach_input_desktop, capture_primary_screen, current_thread_desktop_name, input_desktop_name,
    process_window_station_name, InputDesktop, Screen,
};
#[cfg(test)]
mod tests {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use super::host::os_release;
    use super::*;

    #[test]
    fn the_list_names_this_test_process() {
        let processes = processes().expect("a snapshot is available to a normal process");
        let me = std::process::id();
        let found = processes
            .iter()
            .find(|process| process.pid == me)
            .expect("the test's own process is in its own snapshot");
        assert!(!found.name.is_empty());
    }

    #[test]
    fn the_build_names_the_client_release() {
        assert_eq!(os_release("10.0.22631"), "Windows 11");
        assert_eq!(os_release("10.0.26100"), "Windows 11");
        assert_eq!(os_release("10.0.19045"), "Windows 10");
        assert_eq!(os_release("10.0.10240"), "Windows 10");
        assert_eq!(os_release("garbage"), "Windows");
    }

    #[test]
    fn a_spawned_process_can_be_terminated_by_pid() {
        // `ping` is a console program that sleeps between replies, which makes it a process that is
        // alive long enough to be ended on purpose rather than one that may have exited already.
        let mut child = Command::new("cmd")
            .args(["/C", "ping", "-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the child starts");
        let pid = child.id();
        assert!(
            processes()
                .expect("a snapshot")
                .iter()
                .any(|process| process.pid == pid),
            "the child is listed before it is killed"
        );

        terminate(pid).expect("the child can be terminated");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match child.try_wait().expect("the child's status is readable") {
                Some(_) => break,
                None if Instant::now() >= deadline => {
                    let _ = child.kill();
                    panic!("the terminated child did not exit");
                }
                None => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }
}

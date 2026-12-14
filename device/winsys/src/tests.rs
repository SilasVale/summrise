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

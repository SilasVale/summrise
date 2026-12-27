//! Windows job-object tree kill: a run's grandchild must not survive a cancel or a timeout.
//!
//! The helper "tests" below are processes the main tests start through `runs.exec`: the test
//! binary runs itself with a name filter, writes the pids the test watches, and sleeps until the
//! job kills it. They return immediately when the helper environment is absent, so a normal test
//! run executes them as cheap passing tests.

#![cfg(windows)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::capabilities::runs::{ExecOutcome, ExecRequest, Runs};
use crate::remote::{CallControl, CancelReason};
use crate::test_support::TempDir;

/// The directory the helper processes write their pid files into.
const HELPER_DIR_ENV: &str = "SUMMRISE_RUNS_TREE_HELPER_DIR";
/// How long a helper sleeps before exiting on its own; the tests cancel or time out long before.
const HELPER_SLEEP: Duration = Duration::from_secs(120);
/// How long the test waits for the two helper processes to write their pids.
const PID_DEADLINE: Duration = Duration::from_secs(8);
/// How long the test waits for a killed pid to disappear from the process table.
const GONE_DEADLINE: Duration = Duration::from_secs(10);

/// A run fixture: a data directory, a files root and a registry.
fn fixture(label: &str) -> (TempDir, PathBuf, Runs) {
    let dir = TempDir::new(label);
    let data = dir.join("data");
    let root = dir.join("root");
    std::fs::create_dir_all(&data).expect("the data directory is creatable");
    std::fs::create_dir_all(&root).expect("the files root is creatable");
    let runs = Runs::new(&data, &root);
    (dir, root, runs)
}

/// A request that runs the test binary's helper parent; the parent starts the helper leaf as its
/// grandchild for the run.
fn helper_request(helper_dir: &Path, timeout_ms: u64) -> ExecRequest {
    let exe = std::env::current_exe().expect("the test executable path");
    let mut env = BTreeMap::new();
    env.insert(
        HELPER_DIR_ENV.to_owned(),
        helper_dir.to_string_lossy().into_owned(),
    );
    ExecRequest {
        command: exe.to_string_lossy().into_owned(),
        args: vec!["job_tree_helper_parent".to_owned()],
        timeout_ms: Some(timeout_ms),
        env,
        ..ExecRequest::default()
    }
}

/// Poll one pid file until it holds a number or the deadline passes.
fn read_pid(path: &Path) -> u32 {
    let deadline = Instant::now() + PID_DEADLINE;
    loop {
        if let Ok(text) = std::fs::read_to_string(path) {
            if let Ok(pid) = text.trim().parse::<u32>() {
                return pid;
            }
        }
        assert!(
            Instant::now() < deadline,
            "the helper wrote {}",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Wait for the helper parent and its grandchild to announce their pids.
fn wait_for_pids(helper_dir: &Path) -> (u32, u32) {
    let parent = read_pid(&helper_dir.join("parent.pid"));
    let leaf = read_pid(&helper_dir.join("leaf.pid"));
    (parent, leaf)
}

/// Whether the process table currently lists `pid`.
fn running(pid: u32) -> bool {
    summrise_winsys::processes()
        .map(|all| all.iter().any(|process| process.pid == pid))
        .unwrap_or(true)
}

/// Wait for `pid` to leave the process table; panics with the deadline when it does not.
fn assert_gone(pid: u32, label: &str) {
    let deadline = Instant::now() + GONE_DEADLINE;
    while running(pid) {
        assert!(
            Instant::now() < deadline,
            "the run's {label} (pid {pid}) must not survive the tree kill"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// The helper parent: write its pid, start the leaf as a grandchild, and stay alive until killed.
#[test]
fn job_tree_helper_parent() {
    let Some(dir) = std::env::var_os(HELPER_DIR_ENV) else {
        return;
    };
    let dir = PathBuf::from(dir);
    std::fs::write(dir.join("parent.pid"), std::process::id().to_string())
        .expect("the parent pid file is writable");
    let exe = std::env::current_exe().expect("the test executable path");
    let leaf = Command::new(exe)
        .arg("job_tree_helper_leaf")
        .env(HELPER_DIR_ENV, &dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("the helper leaf starts");
    std::fs::write(dir.join("leaf.pid"), leaf.id().to_string())
        .expect("the leaf pid file is writable");
    std::thread::sleep(HELPER_SLEEP);
}

/// The helper grandchild: stay alive until the run's job ends it.
#[test]
fn job_tree_helper_leaf() {
    if std::env::var_os(HELPER_DIR_ENV).is_none() {
        return;
    }
    std::thread::sleep(HELPER_SLEEP);
}

/// A cancelled run's Job Object ends both the direct child and the grandchild it started.
#[test]
fn a_cancelled_run_kills_its_grandchild() {
    let (_dir, root, runs) = fixture("runs-win-cancel-tree");
    let helper = root.join("helper");
    std::fs::create_dir_all(&helper).expect("the helper directory is creatable");
    let control = CallControl::new(u64::MAX);
    let cancel = control.clone();
    let worker_runs = runs.clone();
    let request = helper_request(&helper, 60_000);
    let worker =
        std::thread::spawn(move || worker_runs.exec_with_key_cancellable(request, Some(control)));

    let (parent, leaf) = wait_for_pids(&helper);
    assert!(running(parent), "the helper parent runs before the cancel");
    assert!(
        running(leaf),
        "the helper grandchild runs before the cancel"
    );

    cancel.cancel(CancelReason::CallerCancelled);
    let outcome = worker.join().expect("the run worker joins");
    let ExecOutcome::Completed(result) = outcome.expect("a cancelled run still answers") else {
        panic!("a synchronous run returns its result");
    };
    assert!(result.cancelled, "the result names the cancellation");
    assert!(!result.timed_out, "a cancel is not a timeout");

    assert_gone(parent, "direct child");
    assert_gone(leaf, "grandchild");
}

/// A timed-out run's Job Object ends both the direct child and the grandchild it started.
#[test]
fn a_timed_out_run_kills_its_grandchild() {
    let (_dir, root, runs) = fixture("runs-win-timeout-tree");
    let helper = root.join("helper");
    std::fs::create_dir_all(&helper).expect("the helper directory is creatable");
    let worker_runs = runs.clone();
    // Ten seconds leaves the nested helper processes time to start on a loaded runner; the parent
    // sleeps far longer, so only the timeout can end it.
    let request = helper_request(&helper, 10_000);
    let worker = std::thread::spawn(move || worker_runs.exec_with_key_cancellable(request, None));

    let (parent, leaf) = wait_for_pids(&helper);
    assert!(running(parent), "the helper parent runs before the timeout");
    assert!(
        running(leaf),
        "the helper grandchild runs before the timeout"
    );

    let outcome = worker.join().expect("the run worker joins");
    let ExecOutcome::Completed(result) = outcome.expect("a timed-out run still answers") else {
        panic!("a synchronous run returns its result");
    };
    assert!(result.timed_out, "the timeout expired: {result:?}");
    assert_eq!(result.exit_code, None, "a killed tree has no exit code");

    assert_gone(parent, "direct child");
    assert_gone(leaf, "grandchild");
}

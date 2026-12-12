//! Launch, retry and profile-sweep tests, moved out of `browser::tests` as a pure move.

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use nix::sys::signal::{killpg, Signal};

use crate::test_support::TempDir;

use super::fixtures::*;
use super::*;

#[tokio::test]
async fn without_a_helper_the_user_session_launch_declines() {
    // No `helper::install` in this process, so the preference must fall through to the service's
    // own launch rather than block or panic.
    assert!(launch_in_the_user_session(500).await.is_none());
}

#[tokio::test]
async fn a_launch_after_a_leaked_browser_uses_a_fresh_profile() {
    let _gate = launch_gate().await;
    let Some(chrome) = chrome_or_skip() else {
        return;
    };
    let dir = TempDir::new("browser-fresh-profile");
    let data = dir.join("data");
    fs::create_dir_all(&data).expect("the data directory is creatable");
    let profiles = data.join("chrome-profile");

    // First launch, with a tab that a second browser must not inherit.
    let first = BrowserRegistry::with_chrome(&data, chrome.clone());
    let leaked_tab = first
        .open(&data_url("SUMMRISE_LEAKED_TAB"))
        .await
        .expect("the first browser opens a tab");
    let mut leaked_ids: Vec<String> = first
        .list()
        .await
        .expect("the first browser lists")
        .into_iter()
        .map(|target| target.id)
        .collect();
    leaked_ids.push(leaked_tab);

    // Take the browser out of the registry and never drop it: this is the device process that
    // was killed while Chrome kept running and kept its profile's lock.
    let browser = first
        .browser
        .lock()
        .await
        .take()
        .expect("the first browser is running");
    let leaked_pid = browser
        .child
        .as_ref()
        .expect("the service started this browser")
        .id();
    std::mem::forget(browser);

    // A failed assertion must not leave the leaked browser running: its own Drop was what was
    // suppressed, so this guard owns the group-kill instead.
    struct LeakedGroup(Option<u32>);
    impl Drop for LeakedGroup {
        fn drop(&mut self) {
            if let Some(pid) = self.0 {
                let _ = killpg(Pid::from_raw(pid as i32), Signal::SIGKILL);
            }
        }
    }
    let mut leaked = LeakedGroup(Some(leaked_pid));

    // Every launch gets its own profile, so the locked old one cannot wedge this one.
    let second = BrowserRegistry::with_chrome(&data, chrome);
    let targets = second
        .list()
        .await
        .expect("a launch succeeds while the leaked browser still runs");
    assert_eq!(
        targets
            .iter()
            .filter(|target| target.kind == "page")
            .count(),
        1,
        "the second browser has its own single page: {targets:?}"
    );
    assert!(
        !targets.iter().any(|target| leaked_ids.contains(&target.id)),
        "the leaked browser's tabs are not the second browser's: {targets:?}"
    );
    second.shutdown().await;

    // The leaked Chrome is this test's own child; close its group so nothing is left running.
    killpg(Pid::from_raw(leaked_pid as i32), Signal::SIGKILL).expect("the leaked group is killed");
    leaked.0 = None;
    assert_eq!(
        leftover_chrome(&profiles).await,
        Vec::<u32>::new(),
        "the test leaves no chrome behind"
    );
}

#[test]
fn the_fake_chrome_probe_runs_nothing() {
    let dir = TempDir::new("browser-fake-chrome");
    let marker = dir.join("marker");
    let chrome = fake_chrome(&dir, &format!("echo ran > \"{}\"", marker.display()));
    let status = Command::new(&chrome)
        .arg(FAKE_CHROME_PROBE)
        .status()
        .expect("the fake chrome can be probed");
    assert!(status.success(), "the probe exits 0");
    assert!(
        !marker.exists(),
        "the probe argument must not run the fake chrome's body"
    );
}

#[tokio::test]
async fn a_launch_failure_reports_the_exit_status_and_stderr_tail() {
    let dir = TempDir::new("browser-launch-exit");
    let data = dir.join("data");
    fs::create_dir_all(&data).expect("the data directory is creatable");
    let chrome = fake_chrome(&dir, "echo SUMMRISE_EXIT_MARKER >&2\nexit 7");
    let registry = BrowserRegistry::with_chrome(&data, chrome);

    let error = registry
        .list()
        .await
        .expect_err("the fake browser exits before opening a port");
    let message = error.to_string();
    assert!(
        message.contains("exit status: 7"),
        "the exit status is named: {message}"
    );
    assert!(
        message.contains("SUMMRISE_EXIT_MARKER"),
        "the stderr tail is quoted: {message}"
    );
}

#[tokio::test]
async fn a_bind_failure_is_retried_and_stops_after_three_attempts() {
    let dir = TempDir::new("browser-launch-retry");
    let data = dir.join("data");
    fs::create_dir_all(&data).expect("the data directory is creatable");
    let counter = dir.join("attempts");
    let chrome = fake_chrome(
        &dir,
        &format!(
            "echo 'bind() failed: Address already in use' >&2\necho attempt >> \"{}\"\nexit 1",
            counter.display()
        ),
    );
    let registry = BrowserRegistry::with_chrome(&data, chrome);

    let error = registry
        .list()
        .await
        .expect_err("a port that cannot be bound is a launch failure");
    let message = error.to_string();
    let attempts = fs::read_to_string(&counter)
        .unwrap_or_default()
        .lines()
        .count();
    assert_eq!(
        attempts, 3,
        "a bind failure is retried up to three attempts: {message}"
    );
    assert!(message.contains("exit status: 1"), "{message}");
    assert!(message.contains("bind() failed"), "{message}");
}

#[test]
fn the_retry_decision_retries_only_a_bind_failure() {
    assert_eq!(
        next_action(LaunchOutcome::BindFailure, 1),
        LaunchAction::Retry(2)
    );
    assert_eq!(
        next_action(LaunchOutcome::BindFailure, 2),
        LaunchAction::Retry(3)
    );
    assert_eq!(
        next_action(LaunchOutcome::BindFailure, MAX_LAUNCH_ATTEMPTS),
        LaunchAction::Fail,
        "the third attempt is the last"
    );
    for outcome in [
        LaunchOutcome::Timeout,
        LaunchOutcome::Exited,
        LaunchOutcome::Malformed,
        LaunchOutcome::Other,
    ] {
        assert_eq!(
            next_action(outcome, 1),
            LaunchAction::Fail,
            "{outcome:?} is not worth another port"
        );
    }
}

#[test]
fn a_bind_failure_is_recognised_from_chrome_stderr() {
    for stderr in [
        "[1:2:ERROR:socket_win.cc(56)] bind() failed: Only one usage of each socket address \
         (protocol/network address/port) is normally permitted. (10048)",
        "socket_posix.cc: bind() failed: Address already in use (98)",
        "Cannot start http server for devtools.",
    ] {
        assert!(looks_like_bind_failure(stderr), "{stderr}");
    }
    assert!(!looks_like_bind_failure(
        "GPU process isn't usable. Goodbye."
    ));
}

#[tokio::test]
async fn a_launch_probe_timeout_names_the_port_and_the_live_child() {
    let dir = TempDir::new("browser-probe-timeout");
    let data = dir.join("data");
    fs::create_dir_all(&data).expect("the data directory is creatable");
    let chrome = fake_chrome(&dir, "echo SUMMRISE_PROBE_MARKER >&2\nsleep 30");
    let registry = BrowserRegistry::with_chrome_timeout(&data, chrome, 1_000);

    let started = Instant::now();
    let error = registry
        .list()
        .await
        .expect_err("a browser that never answers is a launch failure");
    let elapsed = started.elapsed();
    let message = error.to_string();

    assert!(
        elapsed < Duration::from_secs(5),
        "the configurable readiness bound is used: {elapsed:?}"
    );
    assert!(
        message.contains("chrome is still running"),
        "the timeout says the child is alive: {message}"
    );
    assert!(
        message.contains("SUMMRISE_PROBE_MARKER"),
        "the timeout quotes the stderr tail: {message}"
    );
    let port = message.split("127.0.0.1:").nth(1).and_then(|rest| {
        rest.split(|character: char| !character.is_ascii_digit())
            .next()
            .and_then(|digits| digits.parse::<u16>().ok())
    });
    assert!(
        port.is_some_and(|port| port > 1024),
        "the chosen port is named in the failure: {message}"
    );
}

#[tokio::test]
async fn a_launch_sweeps_dead_profiles_and_keeps_a_live_one() {
    let _gate = launch_gate().await;
    use std::os::unix::fs::symlink;

    let Some(chrome) = chrome_or_skip() else {
        return;
    };
    let dir = TempDir::new("browser-sweep");
    let data = dir.join("data");
    let profiles = data.join("chrome-profile");
    fs::create_dir_all(&profiles).expect("the profile root is creatable");

    // A lock naming a pid that cannot exist: the device was killed and this profile is dead.
    let stale = profiles.join("run-stale");
    fs::create_dir_all(&stale).expect("the stale profile is creatable");
    symlink("host-999999999", stale.join("SingletonLock")).expect("the stale lock is creatable");

    // No lock, but a day old: a failed launch's leftover.
    let old = profiles.join("run-old");
    fs::create_dir_all(&old).expect("the old profile is creatable");
    fs::File::open(&old)
        .expect("the old profile opens")
        .set_modified(SystemTime::now() - Duration::from_secs(25 * 60 * 60))
        .expect("the old profile's mtime is settable");

    // A lock naming this live test process: never swept, whoever owns it.
    let live = profiles.join("run-live");
    fs::create_dir_all(&live).expect("the live profile is creatable");
    symlink(
        format!("host-{}", std::process::id()),
        live.join("SingletonLock"),
    )
    .expect("the live lock is creatable");

    let registry = BrowserRegistry::with_chrome(&data, chrome);
    registry.list().await.expect("the browser starts");

    assert!(!stale.exists(), "a stale lock is swept");
    assert!(!old.exists(), "a profile older than a day is swept");
    assert!(
        live.exists(),
        "a profile whose lock names a live process is kept"
    );
    let directories: Vec<String> = fs::read_dir(&profiles)
        .expect("the profile root reads")
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        directories.len(),
        2,
        "only the live profile and this launch's remain: {directories:?}"
    );

    registry.shutdown().await;
    assert!(
        live.exists(),
        "shutdown touches only the profile it created"
    );
    assert_eq!(
        fs::read_dir(&profiles)
            .expect("the profile root reads")
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .count(),
        1,
        "this launch's profile is gone and the live one is untouched"
    );
}

#[tokio::test]
async fn a_missing_chrome_binary_is_a_typed_refusal() {
    let dir = TempDir::new("browser-missing-chrome");
    let data = dir.join("data");
    fs::create_dir_all(&data).expect("the data directory is creatable");
    let registry =
        BrowserRegistry::with_chrome(&data, PathBuf::from("/nonexistent/summrise-chrome"));

    let error = registry
        .list()
        .await
        .expect_err("there is no browser to start");

    assert!(matches!(error, BrowserError::Spawn { .. }), "{error:?}");
    assert!(
        error.to_string().contains("cannot start"),
        "the refusal names the failed start: {error}"
    );
}

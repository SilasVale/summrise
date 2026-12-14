//! The SCM service mode: a service runs the launcher, serves, and stops on request.

use super::*;

/// The SCM service mode, once: a service created by `sc.exe` (not by the product's installer) runs
/// `summrise-launch service`, serves, and stops its app child when the SCM asks it to. `Drop` is
/// the `finally`: a panic still stops and deletes the service.
///
/// `#[ignore]`, not an early return (I8): the workspace run on Windows must not silently pass this
/// test, and the CI job runs it by exact name with `--ignored`. It needs an elevated shell
/// (GitHub's Windows runner is elevated).
#[test]
#[ignore = "registers a real SCM service; run elevated by exact name with --ignored"]
fn the_service_mode_serves_and_stops_through_the_scm() {
    require_fixture_key();

    let mut fixture = Fixture::new("scm");
    fixture.prepare_baseline();

    // `binPath=` needs the executable quoted when the path contains spaces; the value is passed as
    // one argv entry and `sc.exe` keeps the inner quotes. `start= auto` is the documented spelling
    // (the space is sc.exe's, not the shell's). `--service-name` is what makes the launcher's
    // dispatcher table key match the name `sc.exe` created: without it the table says
    // `SummriseLaunch` and `StartServiceCtrlDispatcher` refuses this service by name.
    let bin_path = format!(
        "\"{}\" service --service-name {SERVICE_TEST_NAME} --install \"{}\" --data \"{}\" --port {}",
        launcher_exe(),
        fixture.install.display(),
        fixture.data.display(),
        fixture.port
    );

    // A leftover from an interrupted run would fail `create` with 1073; removing it first makes the
    // test retryable on a runner that is reused. Both failures are ignored on purpose.
    let _ = sc(&["stop", SERVICE_TEST_NAME]);
    let _ = sc(&["delete", SERVICE_TEST_NAME]);
    std::thread::sleep(Duration::from_millis(500));

    let create = sc(&[
        "create",
        SERVICE_TEST_NAME,
        "binPath=",
        &bin_path,
        "start=",
        "auto",
    ]);
    assert!(
        create.status.success(),
        "sc create failed (this test needs an elevated shell):\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&create.stdout),
        String::from_utf8_lossy(&create.stderr)
    );
    let mut service = ScmService { created: true };

    let start = sc(&["start", SERVICE_TEST_NAME]);
    assert!(
        start.status.success(),
        "sc start failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&start.stdout),
        String::from_utf8_lossy(&start.stderr)
    );

    let health = fixture.wait_healthy_version(BASELINE_VERSION);
    assert_health(&health, BASELINE_VERSION);
    let (status, body) =
        http_get(fixture.port, "/api/state", Some(&fixture.token)).expect("query /api/state");
    assert_eq!(status, 200, "the service's app answers /api/state: {body}");
    State::parse(&body).expect("the service's app writes the state document");

    // Stop through the SCM, not the console pid files: this is the path a device's service takes.
    let stop = sc(&["stop", SERVICE_TEST_NAME]);
    assert!(
        stop.status.success(),
        "sc stop failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&stop.stdout),
        String::from_utf8_lossy(&stop.stderr)
    );
    assert!(
        service.wait_stopped(Duration::from_secs(30)),
        "the service did not reach STOPPED after sc stop"
    );
    // A CLEAN STOP MUST LOOK CLEAN. `ServiceSpecific(0)` reports Win32 1066
    // (ERROR_SERVICE_SPECIFIC_ERROR), the SCM counts that as a failure and runs the configured
    // recovery actions — the service an operator just stopped starts again by itself. The exit code
    // is the observable that decides it.
    assert_eq!(
        service.win32_exit_code(),
        Some(0),
        "a clean stop reports exit code 0, not a service-specific error"
    );
    // ...and it stays stopped: no recovery action may resurrect it inside the stop window.
    std::thread::sleep(Duration::from_secs(5));
    let later = sc(&["query", SERVICE_TEST_NAME]);
    assert!(
        String::from_utf8_lossy(&later.stdout)
            .to_ascii_uppercase()
            .contains("STOPPED"),
        "the recovered service was restarted by the SCM after a clean stop: {}",
        String::from_utf8_lossy(&later.stdout)
    );
    // The launcher's control handler kills the app child on the way down; the port going quiet is
    // the evidence, and it is what a restarting device needs.
    fixture.wait_health_down();

    assert!(
        service.delete(),
        "the service was deleted, not left behind for the runner"
    );

    let root = fixture.root.clone();
    drop(fixture);
    assert!(
        !root.exists(),
        "the temporary install tree survived cleanup: {}",
        root.display()
    );
}

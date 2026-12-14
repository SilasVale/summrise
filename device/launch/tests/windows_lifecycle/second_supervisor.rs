//! The per-install supervisor lock: a second supervisor is refused and the first keeps serving.

use super::*;

/// NEW-2: one supervisor per install. A second `run` against the same install must exit nonzero
/// quickly and name the install, and the first supervisor must keep serving.
#[test]
fn a_second_supervisor_for_the_same_install_exits_nonzero() {
    require_fixture_key();

    let mut fixture = Fixture::new("single-instance");
    fixture.prepare_baseline();
    fixture.start_launcher();
    fixture.wait_healthy_version(BASELINE_VERSION);

    let started = Instant::now();
    let second = Command::new(launcher_exe())
        .arg("run")
        .arg("--install")
        .arg(&fixture.install)
        .arg("--data")
        .arg(&fixture.data)
        .arg("--port")
        .arg(fixture.port.to_string())
        .stdin(Stdio::null())
        .output()
        .expect("run a second supervisor for the same install");
    let elapsed = started.elapsed();
    let stderr = String::from_utf8_lossy(&second.stderr);

    assert!(
        !second.status.success(),
        "a second supervisor must exit nonzero instead of racing the first: {stderr}"
    );
    assert!(
        elapsed < Duration::from_secs(10),
        "the rejected supervisor exited after {elapsed:?}, not promptly"
    );
    assert!(
        stderr.contains("another supervisor"),
        "the refusal must name the other instance: {stderr}"
    );
    assert!(
        stderr.contains(&fixture.install.display().to_string()),
        "the refusal must name the install: {stderr}"
    );

    fixture.assert_launcher_running();
    fixture.wait_healthy_version(BASELINE_VERSION);
    fixture.stop_launcher();
}

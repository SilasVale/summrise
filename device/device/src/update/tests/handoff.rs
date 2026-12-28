//! The hand-off's tests: the launcher call and the answer it gives.

use super::*;

/// A launcher that refuses the version, as a failed health probe does.
struct RefusingLauncher;

impl Launcher for RefusingLauncher {
    fn perform(&self, _call: &LauncherCall) -> Result<(), StageError> {
        Err(StageError::Launcher {
            code: Some(1),
            reason: "launch: version 2.0.3 failed its health check and was not made current"
                .to_owned(),
        })
    }
}

fn argv(call: &LauncherCall) -> Vec<String> {
    call.arguments()
        .iter()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect()
}

#[test]
fn a_pointer_managed_install_hands_the_version_to_the_launcher() {
    let dir = TempDir::new("handoff-versioned");
    let install = pointer_install(&dir, "1.0.0");
    let data = dir.join("data");
    let key = signing_key();
    let bytes = b"the release bytes";
    let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");
    let released = stage(bytes, &manifest, &key.verifying_key(), &install)
        .expect("a pointer-managed install stages");

    let launcher = RecordingLauncher::default();
    let options = HandoffOptions::pointer()
        .with_data(Some(data.clone()))
        .with_port(Some(18_080));
    let handoff = hand_off_with(&install, &released, &options, &launcher)
        .expect("the launcher accepts the staged version");

    assert_eq!(
        handoff,
        Handoff::Installed {
            mode: LauncherMode::InstallVersion
        },
        "a supervised handoff only asks the launcher to move the pointer"
    );
    let calls = launcher.calls.borrow();
    assert_eq!(calls.len(), 1, "one handoff is one launcher call");
    let call = &calls[0];
    assert_eq!(call.launcher, install.join(LAUNCHER_EXE));
    assert_eq!(call.version_dir, install.join("versions").join("2.0.3"));
    assert_eq!(
        call.sidecar,
        install.join("versions").join("2.0.3").join(VERSION_SIDECAR)
    );
    assert_eq!(call.install, install);
    assert_eq!(call.data.as_deref(), Some(data.as_path()));
    assert_eq!(call.port, Some(18_080));

    let arguments = argv(call);
    assert_eq!(arguments[0], "--install-version");
    assert_eq!(arguments[1], call.version_dir.display().to_string());
    assert_eq!(arguments[2], call.sidecar.display().to_string());
    let expected = vec![
        "--install".to_owned(),
        install.display().to_string(),
        "--data".to_owned(),
        data.display().to_string(),
        "--port".to_owned(),
        "18080".to_owned(),
    ];
    assert_eq!(&arguments[3..], expected.as_slice());
    assert!(
        !swap_request_path(&install).exists(),
        "a versioned handoff never writes the legacy request"
    );
    assert_eq!(
        fs::read_to_string(install.join("current.txt")).expect("the pointer is readable"),
        "1.0.0\n",
        "the launcher moves the pointer; the stager's call does not"
    );
}

#[test]
fn a_restart_required_hand_off_runs_apply() {
    let dir = TempDir::new("handoff-apply");
    let install = pointer_install(&dir, "1.0.0");
    let key = signing_key();
    let bytes = b"the release bytes";
    let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");
    let released = stage(bytes, &manifest, &key.verifying_key(), &install)
        .expect("a pointer-managed install stages");

    let launcher = RecordingLauncher::default();
    let handoff = hand_off_with(&install, &released, &HandoffOptions::restart(), &launcher)
        .expect("the launcher applies the staged version");

    assert_eq!(
        handoff,
        Handoff::Installed {
            mode: LauncherMode::Apply
        },
        "when the service must restart, the handoff is --apply"
    );
    assert_eq!(argv(&launcher.calls.borrow()[0])[0], "--apply");
}

/// A rollback restores a Setup-installed version directory whose first-generation sidecar is
/// signed by the launcher key. `--apply` verifies the release key only and refuses it; the
/// rollback handoff must therefore ask for `--install-version ... --restart`, which accepts both
/// keys and still restarts the owner.
#[test]
fn a_rollback_hand_off_runs_install_version_with_restart() {
    let dir = TempDir::new("handoff-rollback");
    let install = pointer_install(&dir, "1.0.0");
    let data = dir.join("data");
    let key = signing_key();
    let bytes = b"the release bytes";
    let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");
    let released = stage(bytes, &manifest, &key.verifying_key(), &install)
        .expect("a pointer-managed install stages");

    let launcher = RecordingLauncher::default();
    let options = HandoffOptions::rollback()
        .with_data(Some(data.clone()))
        .with_port(Some(18_080));
    let handoff = hand_off_with(&install, &released, &options, &launcher)
        .expect("the launcher accepts the rollback handoff");

    assert_eq!(
        handoff,
        Handoff::Installed {
            mode: LauncherMode::InstallVersion
        },
        "rollback uses the two-key --install-version mode, not --apply"
    );
    let calls = launcher.calls.borrow();
    assert_eq!(calls.len(), 1, "one handoff is one launcher call");
    let call = &calls[0];
    assert!(call.restart, "rollback still restarts the owner");
    let arguments = argv(call);
    assert_eq!(arguments[0], "--install-version");
    assert_eq!(arguments[1], call.version_dir.display().to_string());
    assert_eq!(arguments[2], call.sidecar.display().to_string());
    assert_eq!(
        arguments.last().map(String::as_str),
        Some("--restart"),
        "the restart flag is passed to --install-version"
    );
    assert!(arguments.contains(&"--install".to_owned()));
    assert!(arguments.contains(&"--data".to_owned()));
    assert!(arguments.contains(&"--port".to_owned()));
}

/// `--apply` takes the staged *file*: its loader hashes that path as the artifact. The
/// version directory is what `--install-version` takes. The 0.3.286 check staged the file
/// correctly and then handed the directory to `--apply`, so the launcher refused a missing
/// artifact at `<install>/versions/0.3.286`.
#[test]
fn a_restart_hand_off_hands_the_launcher_the_staged_file_not_its_directory() {
    let dir = TempDir::new("handoff-apply-file");
    let install = pointer_install(&dir, "1.0.0");
    let key = signing_key();
    let bytes = b"the release bytes";
    let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");
    let released = stage(bytes, &manifest, &key.verifying_key(), &install)
        .expect("a pointer-managed install stages");

    let launcher = RecordingLauncher::default();
    hand_off_with(&install, &released, &HandoffOptions::restart(), &launcher)
        .expect("the launcher is handed the staged file");

    let staged = version_exe(&install, "2.0.3");
    assert!(
        staged.is_file(),
        "the fixture install root holds the artifact at the path the launcher reads: {}",
        staged.display()
    );
    assert_eq!(
        fs::read(&staged).expect("the staged exe is readable"),
        bytes,
        "the version the stager wrote is the file the launcher is handed"
    );
    let arguments = argv(&launcher.calls.borrow()[0]);
    assert_eq!(arguments[0], "--apply");
    assert_eq!(
        arguments[1],
        staged.display().to_string(),
        "--apply's <staged> is the artifact file, not its version directory"
    );
    assert_eq!(
        arguments[2],
        version_sidecar_path(&install, "2.0.3")
            .display()
            .to_string(),
        "the sidecar beside the staged file is the second argument"
    );
}

/// A stage that did not leave the artifact where the launcher reads it is a failure with the
/// path, never a fake success: the mode must not print `applied` for a version nobody installed.
#[test]
fn a_missing_staged_artifact_is_reported_not_installed() {
    let dir = TempDir::new("handoff-missing-artifact");
    let install = pointer_install(&dir, "1.0.0");
    let key = signing_key();
    let bytes = b"the release bytes";
    let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");
    let released = stage(bytes, &manifest, &key.verifying_key(), &install)
        .expect("a pointer-managed install stages");
    let staged_exe = version_exe(&install, "2.0.3");
    fs::remove_file(&staged_exe).expect("the fixture removes the staged artifact");

    let launcher = RecordingLauncher::default();
    let error = hand_off_with(&install, &released, &HandoffOptions::restart(), &launcher)
        .expect_err("a missing staged artifact is not an install");

    assert!(
        matches!(&error, StageError::MissingArtifact(path) if path == &staged_exe),
        "the refusal names the file the launcher reads: {error:?}"
    );
    assert!(
        error
            .to_string()
            .contains(&staged_exe.display().to_string()),
        "the missing path is in the sentence: {error}"
    );
    assert!(
        launcher.calls.borrow().is_empty(),
        "the launcher is never asked to install an artifact that is not on disk"
    );
    assert_eq!(
        fs::read_to_string(install.join("current.txt")).expect("the pointer is readable"),
        "1.0.0\n",
        "the pointer never moves on a failed handoff"
    );
}

#[test]
fn a_refused_probe_keeps_the_staged_version_and_reports_the_reason() {
    let dir = TempDir::new("handoff-refused");
    let install = pointer_install(&dir, "1.0.0");
    let key = signing_key();
    let bytes = b"the release bytes";
    let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");
    let released = stage(bytes, &manifest, &key.verifying_key(), &install)
        .expect("a pointer-managed install stages");

    let error = hand_off_with(
        &install,
        &released,
        &HandoffOptions::pointer(),
        &RefusingLauncher,
    )
    .expect_err("a failed probe is not an install");

    assert!(
        error.to_string().contains("failed its health check"),
        "the launcher's reason is reported: {error}"
    );
    assert_eq!(
        fs::read(install.join("versions/2.0.3/summrise-device.exe"))
            .expect("the staged version is readable"),
        bytes,
        "a refused probe must not delete the staged version"
    );
    assert_eq!(
        fs::read_to_string(install.join("current.txt")).expect("the pointer is readable"),
        "1.0.0\n",
        "the pointer is the launcher's to move, and it did not move it"
    );
    assert!(
        !swap_request_path(&install).exists(),
        "a versioned handoff does not fall back to the legacy request"
    );
}

#[cfg(unix)]
#[test]
fn the_real_launcher_process_receives_the_mode_and_its_reason_is_reported() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new("handoff-process");
    let install = pointer_install(&dir, "1.0.0");
    let launcher_path = install.join(LAUNCHER_EXE);
    fs::write(
        &launcher_path,
        "#!/bin/sh\necho \"launch: refused $1\" >&2\nexit 1\n",
    )
    .expect("the fake launcher is writable");
    fs::set_permissions(&launcher_path, fs::Permissions::from_mode(0o755))
        .expect("the fake launcher is executable");
    let key = signing_key();
    let bytes = b"the release bytes";
    let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");
    let released = stage(bytes, &manifest, &key.verifying_key(), &install)
        .expect("a pointer-managed install stages");

    let error = hand_off(&install, &released, &HandoffOptions::pointer())
        .expect_err("the fake launcher refuses");

    let message = error.to_string();
    assert!(
        message.contains("launch: refused --install-version"),
        "the launcher is run in --install-version mode and its stderr is the reason: {message}"
    );
}

use super::*;

#[test]
fn restore_copies_the_baseline_when_the_app_is_missing() {
    let tmp = TempDir::new("restore-missing");
    let install = install_dir(&tmp, "install");
    let baseline = write_generation(
        &install,
        Generation::Current,
        "2.0.3",
        b"the trusted baseline",
    );

    assert_eq!(verify_or_restore(&install, &baseline), Restore::Restored);
    assert_eq!(
        fs::read(app_exe(&install)).expect("app exists"),
        b"the trusted baseline"
    );
    assert_eq!(
        sha256_bytes(&fs::read(app_exe(&install)).unwrap()),
        baseline.sidecar.sha256
    );
    assert!(baseline.exe.is_file(), "the baseline is kept, not moved");
}

/// I3: a real repair leaves a machine record. The app consumes this log at start; without it,
/// cutover gate 1's "one deleted-exe repair" evidence does not exist.
#[test]
fn a_restored_app_appends_one_repair_record_and_a_healthy_app_appends_none() {
    let tmp = TempDir::new("repair-log");
    let install = install_dir(&tmp, "install");
    let baseline = write_generation(
        &install,
        Generation::Current,
        "2.0.3",
        b"the trusted baseline",
    );

    // The app already matches: nothing was repaired, so nothing is recorded.
    fs::copy(&baseline.exe, app_exe(&install)).expect("the fixture app is the baseline bytes");
    assert_eq!(
        verify_or_restore_at_startup(&install, &baseline),
        Restore::Ok
    );
    assert!(
        !repair_log(&install).exists(),
        "a healthy start must not invent a repair"
    );

    fs::remove_file(app_exe(&install)).expect("the fixture app is deleted");
    assert_eq!(
        verify_or_restore_at_startup(&install, &baseline),
        Restore::Restored
    );

    let text = fs::read_to_string(repair_log(&install)).expect("the repair log is written");
    assert_eq!(text.lines().count(), 1, "one repair, one line: {text}");
    let record: serde_json::Value =
        serde_json::from_str(text.trim()).expect("the repair record is JSON");
    assert_eq!(record["kind"], "repaired");
    assert_eq!(record["from"], "baseline");
    assert_eq!(
        record["sha256"], baseline.sidecar.sha256,
        "the record names the bytes that were restored"
    );
    assert!(
        record["ts_ms"].as_u64().is_some_and(|ts| ts > 0),
        "the record is timestamped: {record}"
    );

    // Append-only: a second repair is a second line, never a rewrite of the first.
    fs::remove_file(app_exe(&install)).expect("the fixture app is deleted again");
    assert_eq!(
        verify_or_restore_at_startup(&install, &baseline),
        Restore::Restored
    );
    let text = fs::read_to_string(repair_log(&install)).expect("the repair log is written");
    assert_eq!(text.lines().count(), 2, "repairs append: {text}");
}

/// I3 precedence (round 2): a rollback during a swap restores the app through the same code as
/// a startup repair, but it is not a self-repair. Its outcome is the swap result ("rolled back
/// from X"); writing a repair record too would let the repair verdict overwrite the more
/// specific one on the next start.
#[test]
fn a_swap_rollback_restore_writes_no_repair_record() {
    let tmp = TempDir::new("rollback-no-repair");
    let install = install_dir(&tmp, "install");
    let baseline = write_generation(
        &install,
        Generation::Current,
        "2.0.3",
        b"the trusted baseline",
    );
    fs::write(app_exe(&install), b"the failed candidate")
        .expect("the failed candidate is installed over the app");

    let restored = restore_current_app(&install).expect("the rollback restores the trusted pair");

    assert_eq!(restored.sidecar.version, baseline.sidecar.version);
    assert_eq!(
        fs::read(app_exe(&install)).expect("the restored app"),
        b"the trusted baseline",
        "the rollback put the trusted bytes back"
    );
    assert!(
        !repair_log(&install).exists(),
        "a swap rollback is recorded by swap.result.json, not by repair.log"
    );
}

#[test]
fn restore_replaces_a_zero_length_app() {
    let tmp = TempDir::new("restore-empty");
    let install = install_dir(&tmp, "install");
    let baseline = write_generation(&install, Generation::Current, "2.0.3", b"baseline bytes");
    fs::write(app_exe(&install), b"").unwrap();

    assert_eq!(verify_or_restore(&install, &baseline), Restore::Restored);
    assert_eq!(fs::read(app_exe(&install)).unwrap(), b"baseline bytes");
}

#[test]
fn restore_replaces_a_corrupt_app() {
    let tmp = TempDir::new("restore-corrupt");
    let install = install_dir(&tmp, "install");
    let baseline = write_generation(&install, Generation::Current, "2.0.3", b"baseline bytes");
    fs::write(app_exe(&install), b"something else entirely").unwrap();

    assert_eq!(verify_or_restore(&install, &baseline), Restore::Restored);
    assert_eq!(fs::read(app_exe(&install)).unwrap(), b"baseline bytes");
}

#[test]
fn matching_app_is_left_alone() {
    let tmp = TempDir::new("restore-ok");
    let install = install_dir(&tmp, "install");
    let baseline = write_generation(&install, Generation::Current, "2.0.3", b"baseline bytes");
    fs::write(app_exe(&install), b"baseline bytes").unwrap();
    let before = fs::metadata(app_exe(&install)).unwrap().modified().ok();

    assert_eq!(verify_or_restore(&install, &baseline), Restore::Ok);
    let after = fs::metadata(app_exe(&install)).unwrap().modified().ok();
    assert_eq!(before, after, "a valid app must not be rewritten");
}

#[test]
fn a_baseline_that_does_not_match_the_sidecar_needs_a_human() {
    let tmp = TempDir::new("baseline-wrong");
    let install = install_dir(&tmp, "install");
    write_generation(
        &install,
        Generation::Current,
        "2.0.3",
        b"actual baseline bytes",
    );
    // The sidecar names different bytes, so the only copy we could repair from is untrusted.
    let sidecar = sidecar_for("2.0.3", b"expected baseline bytes", &signing_key());
    save_sidecar(&generation_sidecar(&install, CURRENT_DIR), &sidecar).unwrap();

    assert_needs_human(resolve_baseline(&install), "hashes to");
    assert!(
        !app_exe(&install).exists(),
        "an untrusted baseline must not be copied over the app"
    );
}

#[test]
fn a_missing_baseline_needs_a_human() {
    let tmp = TempDir::new("baseline-missing");
    let install = install_dir(&tmp, "install");

    assert_needs_human(resolve_baseline(&install), "missing");
    assert!(!app_exe(&install).exists());
}

#[test]
fn restore_works_when_the_install_path_contains_spaces() {
    let tmp = TempDir::new("spaces");
    let install = install_dir(&tmp, "Program Files/Summrise");
    assert!(install.to_string_lossy().contains(' '));
    let baseline = write_generation(
        &install,
        Generation::Current,
        "2.0.3",
        b"baseline in a spaced path",
    );

    assert_eq!(verify_or_restore(&install, &baseline), Restore::Restored);
    assert_eq!(
        fs::read(app_exe(&install)).unwrap(),
        b"baseline in a spaced path"
    );
}

#[test]
fn a_repair_that_cannot_write_tries_three_times_then_needs_a_human() {
    let tmp = TempDir::new("restore-retry");
    let install = install_dir(&tmp, "install");
    let baseline = write_generation(&install, Generation::Current, "2.0.3", b"baseline bytes");
    // A directory at the app path makes every copy attempt fail, without relying on file
    // permissions (which are a no-op for root in CI containers).
    fs::create_dir_all(app_exe(&install)).expect("block the app path");

    match verify_or_restore(&install, &baseline) {
        Restore::NeedsHuman(why) => {
            assert!(
                why.contains("after 3 attempts"),
                "retry count is part of the report: {why}"
            );
        }
        other => panic!("expected NeedsHuman, got {other:?}"),
    }
}

#[test]
fn restoring_the_current_app_repairs_an_inconsistent_current_from_previous() {
    let tmp = TempDir::new("restore-current");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Previous, "2.0.2", b"previous bytes");
    write_generation(&install, Generation::Current, "2.0.3", b"current bytes");
    fs::write(generation_exe(&install, CURRENT_DIR), b"corrupt current").unwrap();

    let baseline = restore_current_app(&install).expect("repair from previous");
    assert_eq!(baseline.generation, Generation::Current);
    assert_eq!(baseline.sidecar.version, "2.0.2");
    assert_eq!(fs::read(app_exe(&install)).unwrap(), b"previous bytes");
}

/// The observed gap (2026-10-22): the supervisor booted the previous generation after the
/// current image was deleted, and **no record said so**. The device came back and the evidence
/// gate 1 asks for did not exist.
#[test]
fn booting_the_previous_generation_records_which_generation_was_booted() {
    let tmp = TempDir::new("boot-previous-record");
    let install = install_dir(&tmp, "install");
    let previous = write_generation(&install, Generation::Previous, "2.0.2", b"previous bytes");
    write_generation(&install, Generation::Current, "2.0.3", b"current bytes");
    fs::remove_file(generation_exe(&install, CURRENT_DIR))
        .expect("the current generation's image is deleted");

    let baseline = restore_from_previous_at_startup(&install).expect("boot previous");
    assert_eq!(baseline.sidecar.version, "2.0.2");

    let text = fs::read_to_string(repair_log(&install)).expect("a record exists");
    assert_eq!(text.lines().count(), 1, "one repair, one line: {text}");
    let record: serde_json::Value = serde_json::from_str(text.trim()).expect("the record is JSON");
    assert_eq!(record["kind"], "repaired");
    assert_eq!(
        record["from"], "previous",
        "the record says which generation was booted, not just that something happened"
    );
    assert_eq!(record["sha256"], previous.sidecar.sha256);
}

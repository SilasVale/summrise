use super::*;

#[test]
fn a_complete_current_generation_is_kept_without_reading_the_seed() {
    let tmp = TempDir::new("ensure-kept");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Current, "2.0.3", b"current bytes");
    let sidecar_before = fs::read(generation_sidecar(&install, CURRENT_DIR)).unwrap();

    let outcome = ensure_baseline(
        &install,
        Some(Path::new("/does/not/exist/seed.json")),
        &test_pubkey_hex(),
        false,
    )
    .expect("a complete current generation is the first case");

    assert_eq!(outcome, BaselineInstall::Kept);
    assert_eq!(
        fs::read(generation_sidecar(&install, CURRENT_DIR)).unwrap(),
        sidecar_before,
        "the installer leaves a verified current generation alone"
    );
}

#[test]
fn the_flat_pair_is_migrated_into_current_with_the_generation_names() {
    let tmp = TempDir::new("ensure-migrate");
    let install = install_dir(&tmp, "install");
    fs::create_dir_all(baseline_dir(&install)).unwrap();
    fs::write(flat_exe(&install), b"flat bytes").unwrap();
    let sidecar = sidecar_for("2.0.3", b"flat bytes", &signing_key());
    save_sidecar(&flat_sidecar(&install), &sidecar).unwrap();

    let outcome = ensure_baseline(&install, None, &test_pubkey_hex(), false)
        .expect("the flat pair migrates without a seed");

    assert_eq!(outcome, BaselineInstall::Migrated);
    match resolve_baseline(&install) {
        BaselineChoice::Current(current) => {
            assert_eq!(current.sidecar.version, "2.0.3");
            assert_eq!(
                current.sidecar_path,
                generation_sidecar(&install, CURRENT_DIR),
                "the flat sidecar was renamed to baseline.json"
            );
            assert_eq!(fs::read(&current.exe).unwrap(), b"flat bytes");
        }
        other => panic!("expected a migrated Current generation, got {other:?}"),
    }
    assert!(
        flat_exe(&install).is_file(),
        "migration copies; it does not delete the old pair"
    );
}

/// A migration is a seed by another name: the launcher key must have signed the pair, or the
/// "first generation" would be whichever sidecar sat beside the install.
#[test]
fn a_flat_pair_signed_by_another_key_is_not_migrated() {
    let tmp = TempDir::new("ensure-migrate-foreign");
    let install = install_dir(&tmp, "install");
    fs::create_dir_all(baseline_dir(&install)).unwrap();
    fs::write(flat_exe(&install), b"flat bytes").unwrap();
    let sidecar = sidecar_for("2.0.3", b"flat bytes", &signing_key());
    save_sidecar(&flat_sidecar(&install), &sidecar).unwrap();

    let other = SigningKey::from_bytes(&[0x77; 32]);
    let other_hex = other
        .verifying_key()
        .as_bytes()
        .iter()
        .fold(String::new(), |mut hex, byte| {
            hex.push_str(&format!("{byte:02x}"));
            hex
        });
    let error = ensure_baseline(&install, None, &other_hex, false)
        .expect_err("a foreign signature must not become the first generation");
    assert!(
        error.contains("cannot migrate the pre-generation baseline"),
        "the refusal names the step and the key: {error}"
    );
    assert!(
        !generation_dir(&install, CURRENT_DIR).exists(),
        "nothing was promoted"
    );
}

/// The supervisor boots a generation only when its sidecar verifies against the launcher key.
#[test]
fn a_generation_must_verify_before_it_can_boot() {
    let tmp = TempDir::new("resolve-signed");
    let install = install_dir(&tmp, "install");
    fs::create_dir_all(baseline_dir(&install)).unwrap();
    fs::write(flat_exe(&install), b"flat bytes").unwrap();
    let sidecar = sidecar_for("2.0.3", b"flat bytes", &signing_key());
    save_sidecar(&flat_sidecar(&install), &sidecar).unwrap();
    ensure_baseline(&install, None, &test_pubkey_hex(), false).expect("the pair is seeded");

    assert!(
        matches!(
            resolve_baseline_signed_with(&install, &[&test_pubkey_hex()]),
            BaselineChoice::Current(_)
        ),
        "the launcher's own signature is bootable"
    );
    let other = SigningKey::from_bytes(&[0x66; 32]);
    let other_hex = other
        .verifying_key()
        .as_bytes()
        .iter()
        .fold(String::new(), |mut hex, byte| {
            hex.push_str(&format!("{byte:02x}"));
            hex
        });
    match resolve_baseline_signed_with(&install, &[&other_hex]) {
        BaselineChoice::NeedsHuman(reason) => assert!(
            reason.contains("not signed by this build"),
            "the refusal says why: {reason}"
        ),
        other => panic!("an unsigned generation must not boot: {other:?}"),
    }
}

/// A COMMITTED UPDATE IS RELEASE-SIGNED, AND IT MUST STILL BOOT. The first version of the boot
/// check only accepted the launcher key, so the generation a successful update promoted was called
/// untrusted at the next start, the old one was restored over it, and two updates in one supervisor
/// lifetime left nothing bootable. Both keys are this build's.
#[test]
fn a_release_signed_generation_boots_like_the_launcher_signed_one() {
    let tmp = TempDir::new("two-key-baseline");
    let install = install_dir(&tmp, "install");
    fs::create_dir_all(baseline_dir(&install)).unwrap();
    fs::write(flat_exe(&install), b"seed bytes").unwrap();
    let seed = sidecar_for("1.0.0", b"seed bytes", &signing_key());
    save_sidecar(&flat_sidecar(&install), &seed).unwrap();
    ensure_baseline(&install, None, &test_pubkey_hex(), false).expect("the launcher seeds");

    // The update: a pair signed with the release key, promoted into `baseline/current` exactly as
    // `commit_pending` does after the probe.
    let release_key = SigningKey::from_bytes(&[0x5a; 32]);
    let release_hex =
        release_key
            .verifying_key()
            .as_bytes()
            .iter()
            .fold(String::new(), |mut hex, byte| {
                hex.push_str(&format!("{byte:02x}"));
                hex
            });
    fs::write(app_exe(&install), b"updated bytes").unwrap();
    let updated = sidecar_for("2.0.0", b"updated bytes", &release_key);
    install_generation_pair(&install, &app_exe(&install), &updated)
        .expect("the promoted pair is written");

    let launcher_hex = test_pubkey_hex();
    match resolve_baseline_signed_with(&install, &[&launcher_hex, &release_hex]) {
        BaselineChoice::Current(current) => assert_eq!(current.sidecar.version, "2.0.0"),
        other => panic!("a release-signed generation must boot: {other:?}"),
    }
    // And the bug it pins: the launcher key alone does not accept it.
    assert!(matches!(
        resolve_baseline_signed_with(&install, &[&launcher_hex]),
        BaselineChoice::NeedsHuman(_)
    ));
}

/// The staged sidecar and the swap request are app-writable; the supervisor must not read
/// whatever sits there into memory on every poll.
#[test]
fn an_oversized_sidecar_or_request_is_refused_without_a_full_read() {
    let tmp = TempDir::new("capped-reads");
    let install = install_dir(&tmp, "install");
    fs::create_dir_all(&install).unwrap();
    let big = MAX_SIDECAR_BYTES + 1;

    let sidecar_path = install.join("summrise-device.new.json");
    fs::write(&sidecar_path, vec![b' '; big as usize]).unwrap();
    let error = load_sidecar(&sidecar_path).expect_err("a sidecar has a size limit");
    assert!(
        error.contains("the limit is"),
        "the refusal names the bound: {error}"
    );

    let request_path = install.join("swap.request.json");
    fs::write(
        &request_path,
        vec![b' '; (MAX_SWAP_REQUEST_BYTES + 1) as usize],
    )
    .unwrap();
    match read_swap_request(&request_path, 1) {
        SwapRequestState::Invalid(message) => {
            assert!(message.contains("the limit is"), "{message}")
        }
        other => panic!("an oversized request is invalid, not missing: {other:?}"),
    }
}

#[test]
fn a_flat_pair_whose_hash_disagrees_is_refused_not_promoted() {
    let tmp = TempDir::new("ensure-migrate-bad");
    let install = install_dir(&tmp, "install");
    fs::create_dir_all(baseline_dir(&install)).unwrap();
    fs::write(flat_exe(&install), b"flat bytes").unwrap();
    let sidecar = sidecar_for("2.0.3", b"other bytes", &signing_key());
    save_sidecar(&flat_sidecar(&install), &sidecar).unwrap();

    let error = ensure_baseline(&install, None, &test_pubkey_hex(), false)
        .expect_err("a flat pair that does not hash must be refused");

    assert!(error.contains("hashes to"), "error: {error}");
    assert!(
        !generation_dir(&install, CURRENT_DIR).exists(),
        "a refused migration writes no current generation"
    );
}

#[test]
fn a_missing_baseline_is_seeded_from_the_app_and_the_shipped_sidecar() {
    let tmp = TempDir::new("ensure-seed");
    let install = install_dir(&tmp, "install");
    fs::write(app_exe(&install), b"downloaded app bytes").unwrap();
    let seed = tmp.path().join("seed-baseline.json");
    save_sidecar(
        &seed,
        &sidecar_for("2.0.3", b"downloaded app bytes", &signing_key()),
    )
    .unwrap();

    let outcome = ensure_baseline(&install, Some(&seed), &test_pubkey_hex(), false)
        .expect("the signed seed creates the first generation");

    assert_eq!(outcome, BaselineInstall::Seeded);
    match resolve_baseline(&install) {
        BaselineChoice::Current(current) => {
            assert_eq!(current.sidecar.version, "2.0.3");
            assert_eq!(
                current.sidecar.sha256,
                sha256_bytes(b"downloaded app bytes")
            );
            assert_eq!(fs::read(&current.exe).unwrap(), b"downloaded app bytes");
        }
        other => panic!("expected a seeded Current generation, got {other:?}"),
    }
    assert!(app_exe(&install).is_file(), "seeding copies, not moves");
}

/// C1: the seed sidecar has exactly one owner, the launcher key. A sidecar signed with the
/// release key (the key that signs release documents and updates) must be refused, and the
/// refusal must name the key the operator has to sign with — otherwise the error reads as a
/// corrupt signature and the next hour goes into regenerating keys.
#[test]
fn a_seed_signed_by_the_release_key_is_refused_naming_the_launcher_key() {
    let tmp = TempDir::new("ensure-seed-bad-key");
    let install = install_dir(&tmp, "install");
    fs::write(app_exe(&install), b"downloaded app bytes").unwrap();
    let seed = tmp.path().join("seed-baseline.json");
    let release_key = SigningKey::from_bytes(&OTHER_SEED);
    save_sidecar(
        &seed,
        &sidecar_for("2.0.3", b"downloaded app bytes", &release_key),
    )
    .unwrap();

    let error = ensure_baseline(&install, Some(&seed), &test_pubkey_hex(), false)
        .expect_err("a release-key-signed seed must not become the baseline");

    assert!(
        error.contains("launcher key"),
        "the refusal must name the launcher key: {error}"
    );
    assert!(
        error.contains("SUMMRISE_LAUNCHER_PUBKEY"),
        "the refusal must name the build-time variable that owns the seed: {error}"
    );
    assert!(!generation_dir(&install, CURRENT_DIR).exists());
}

#[test]
fn a_tree_with_no_baseline_and_no_seed_is_refused_with_the_flag_to_pass() {
    let tmp = TempDir::new("ensure-nothing");
    let install = install_dir(&tmp, "install");
    fs::write(app_exe(&install), b"downloaded app bytes").unwrap();

    let error = ensure_baseline(&install, None, &test_pubkey_hex(), false)
        .expect_err("without a seed there is no pair to create");

    assert!(error.contains("--seed-sidecar"), "error: {error}");
    assert!(!generation_dir(&install, CURRENT_DIR).exists());
}

#[cfg(unix)]
#[test]
fn a_planted_tmp_link_cannot_redirect_an_atomic_write_or_copy() {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new("atomic-link");
    let install = install_dir(&tmp, "install");
    let victim = install.join("victim.txt");
    fs::write(&victim, b"untouched").unwrap();

    // The old writer's fixed name; planting it as a link used to make the write go through it.
    let target = generation_sidecar(&install, CURRENT_DIR);
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    symlink(&victim, target.with_file_name("baseline.json.tmp")).unwrap();
    save_sidecar(
        &target,
        &sidecar_for("2.0.3", b"current bytes", &signing_key()),
    )
    .expect("the sidecar write succeeds under a different temp name");
    assert_eq!(fs::read(&victim).unwrap(), b"untouched");
    assert_eq!(load_sidecar(&target).unwrap().version, "2.0.3");

    // The copy half: a planted `<app>.tmp` must not receive the restored binary.
    fs::write(generation_exe(&install, CURRENT_DIR), b"current bytes").unwrap();
    let app = app_exe(&install);
    symlink(&victim, app.with_file_name("summrise-device.exe.tmp")).unwrap();
    let baseline = match resolve_baseline(&install) {
        BaselineChoice::Current(baseline) => baseline,
        other => panic!("expected Current, got {other:?}"),
    };
    assert_eq!(verify_or_restore(&install, &baseline), Restore::Restored);
    assert_eq!(fs::read(&victim).unwrap(), b"untouched");
    assert_eq!(fs::read(&app).unwrap(), b"current bytes");
}

#[test]
fn restore_previous_into_current_restores_the_whole_pair() {
    let tmp = TempDir::new("restore-previous");
    let install = install_dir(&tmp, "install");
    let previous = write_generation(&install, Generation::Previous, "2.0.2", b"previous bytes");
    write_generation(&install, Generation::Current, "2.0.3", b"current bytes");
    fs::write(generation_exe(&install, CURRENT_DIR), b"corrupt").unwrap();

    let restored = restore_previous_into_current(&install).expect("restore");
    assert_eq!(restored.generation, Generation::Current);
    assert_eq!(restored.sidecar.version, "2.0.2");
    assert_eq!(
        fs::read(generation_exe(&install, CURRENT_DIR)).unwrap(),
        b"previous bytes",
        "the binary came from previous"
    );
    assert_eq!(
        load_sidecar(&generation_sidecar(&install, CURRENT_DIR))
            .unwrap()
            .version,
        "2.0.2",
        "the sidecar came from previous, so the pair agrees"
    );
    assert!(
        generation_dir(&install, PREVIOUS_DIR).is_dir(),
        "the fallback generation is kept, not consumed"
    );
    assert_eq!(previous.sidecar.sha256, restored.sidecar.sha256);
}

#[test]
fn restore_previous_refuses_an_inconsistent_previous() {
    let tmp = TempDir::new("restore-previous-bad");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Previous, "2.0.2", b"previous bytes");
    fs::write(generation_exe(&install, PREVIOUS_DIR), b"tampered").unwrap();

    assert!(restore_previous_into_current(&install).is_err());
    assert!(
        !generation_dir(&install, CURRENT_DIR).is_dir(),
        "an untrusted generation must not be copied into current"
    );
}

#[test]
fn the_pending_generation_is_written_as_a_pair_and_can_be_committed() {
    let tmp = TempDir::new("pending-commit");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Current, "2.0.3", b"old bytes");
    let staged = tmp.path().join("staged.exe");
    fs::write(&staged, b"new bytes").unwrap();
    let sidecar = sidecar_for("2.0.4", b"new bytes", &signing_key());

    stage_pending(&install, &staged, &sidecar).expect("stage");
    assert_eq!(
        fs::read(generation_exe(&install, PENDING_DIR)).unwrap(),
        b"new bytes"
    );
    assert_eq!(
        load_sidecar(&generation_sidecar(&install, PENDING_DIR))
            .expect("pending sidecar")
            .version,
        "2.0.4"
    );

    install_pending_over_app(&install, &sidecar).expect("install over app");
    assert_eq!(fs::read(app_exe(&install)).unwrap(), b"new bytes");

    commit_pending(&install).expect("commit");
    assert!(!generation_dir(&install, PENDING_DIR).exists());
    assert_eq!(
        load_sidecar(&generation_sidecar(&install, CURRENT_DIR))
            .unwrap()
            .version,
        "2.0.4"
    );
    assert_eq!(
        fs::read(generation_exe(&install, CURRENT_DIR)).unwrap(),
        b"new bytes"
    );
    assert_eq!(
        load_sidecar(&generation_sidecar(&install, PREVIOUS_DIR))
            .unwrap()
            .version,
        "2.0.3",
        "the generation being replaced became previous"
    );
    assert_eq!(
        fs::read(generation_exe(&install, PREVIOUS_DIR)).unwrap(),
        b"old bytes"
    );
}

#[test]
fn staging_rejects_bytes_that_do_not_match_the_signed_digest() {
    let tmp = TempDir::new("pending-toctou");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Current, "2.0.3", b"old bytes");
    let staged = tmp.path().join("staged.exe");
    fs::write(&staged, b"changed after verification").unwrap();
    let sidecar = sidecar_for("2.0.4", b"the bytes the signature covers", &signing_key());

    assert!(stage_pending(&install, &staged, &sidecar).is_err());
    assert!(
        !generation_dir(&install, PENDING_DIR).exists(),
        "a mismatched copy must not leave a pending generation behind"
    );
}

#[test]
fn a_rollback_restores_the_pre_update_generation_and_keeps_previous() {
    let tmp = TempDir::new("rollback-generation");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Previous, "2.0.2", b"older bytes");
    write_generation(&install, Generation::Current, "2.0.3", b"old bytes");
    let staged = tmp.path().join("staged.exe");
    fs::write(&staged, b"new bytes").unwrap();
    let sidecar = sidecar_for("2.0.4", b"new bytes", &signing_key());

    stage_pending(&install, &staged, &sidecar).expect("stage");
    install_pending_over_app(&install, &sidecar).expect("install the candidate");
    assert_eq!(fs::read(app_exe(&install)).unwrap(), b"new bytes");

    // This is what roll_back does after a failed probe: the pending candidate is discarded and
    // the generation that was current before the attempt is installed again.
    discard_pending(&install).expect("discard");
    let restored = restore_current_app(&install).expect("restore");

    assert_eq!(restored.generation, Generation::Current);
    assert_eq!(restored.sidecar.version, "2.0.3");
    assert_eq!(fs::read(app_exe(&install)).unwrap(), b"old bytes");
    assert_eq!(
        load_sidecar(&generation_sidecar(&install, PREVIOUS_DIR))
            .unwrap()
            .version,
        "2.0.2",
        "the older fallback generation is not consumed by the rollback"
    );
}

#[test]
fn discard_pending_removes_an_unproven_generation() {
    let tmp = TempDir::new("pending-discard");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Current, "2.0.3", b"old bytes");
    let staged = tmp.path().join("staged.exe");
    fs::write(&staged, b"new bytes").unwrap();
    let sidecar = sidecar_for("2.0.4", b"new bytes", &signing_key());
    stage_pending(&install, &staged, &sidecar).expect("stage");

    discard_pending(&install).expect("discard");

    assert!(!generation_dir(&install, PENDING_DIR).exists());
    assert_eq!(
        load_sidecar(&generation_sidecar(&install, CURRENT_DIR))
            .unwrap()
            .version,
        "2.0.3",
        "discarding pending must not promote it"
    );
}

#[test]
fn commit_without_a_pending_generation_is_an_error() {
    let tmp = TempDir::new("commit-missing");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Current, "2.0.3", b"old bytes");
    assert!(commit_pending(&install).is_err());
}

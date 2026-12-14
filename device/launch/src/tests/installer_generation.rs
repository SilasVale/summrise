use super::*;

#[test]
fn an_installer_upgrade_replaces_the_generation_and_keeps_the_old_one_as_previous() {
    let tmp = TempDir::new("ensure-replace");
    let install = install_dir(&tmp, "install");
    fs::write(app_exe(&install), b"the app bytes").unwrap();
    let first = tmp.path().join("seed-1.json");
    save_sidecar(
        &first,
        &sidecar_for("0.1.0", b"the app bytes", &signing_key()),
    )
    .unwrap();
    let outcome = ensure_baseline(&install, Some(&first), &test_pubkey_hex(), false)
        .expect("the first install seeds");
    assert_eq!(outcome, BaselineInstall::Seeded);

    // The installer wrote a new sidecar for the same bytes and asked for a replacement.
    let second = tmp.path().join("seed-2.json");
    save_sidecar(
        &second,
        &sidecar_for("0.2.0", b"the app bytes", &signing_key()),
    )
    .unwrap();
    let outcome = ensure_baseline(&install, Some(&second), &test_pubkey_hex(), true)
        .expect("an installer upgrade replaces the generation");
    assert_eq!(outcome, BaselineInstall::Replaced);

    let current = load_sidecar(&generation_sidecar(&install, CURRENT_DIR)).unwrap();
    assert_eq!(
        current.version, "0.2.0",
        "current is the version just installed"
    );
    let previous = load_sidecar(&generation_sidecar(&install, PREVIOUS_DIR))
        .expect("the replaced generation is kept as previous, so a rollback has a target");
    assert_eq!(previous.version, "0.1.0");
}

#[test]
fn a_replace_without_a_signed_sidecar_is_refused() {
    let tmp = TempDir::new("ensure-replace-refused");
    let install = install_dir(&tmp, "install");
    fs::write(app_exe(&install), b"the app bytes").unwrap();
    let error = ensure_baseline(&install, None, &test_pubkey_hex(), true)
        .expect_err("a replacement needs the sidecar that names the new generation");
    assert!(error.contains("--replace-baseline"), "{error}");
}

#[test]
fn a_replace_on_a_fresh_tree_is_a_seed_not_a_replacement() {
    let tmp = TempDir::new("ensure-replace-fresh");
    let install = install_dir(&tmp, "install");
    fs::write(app_exe(&install), b"fresh app bytes").unwrap();
    let seed = tmp.path().join("seed.json");
    save_sidecar(
        &seed,
        &sidecar_for("1.0.0", b"fresh app bytes", &signing_key()),
    )
    .unwrap();
    let outcome = ensure_baseline(&install, Some(&seed), &test_pubkey_hex(), true)
        .expect("a fresh tree with the installer's pair seeds");
    assert_eq!(
        outcome,
        BaselineInstall::Seeded,
        "there was no generation to replace, so the log must not claim one was rotated"
    );
    assert!(
        !generation_dir(&install, PREVIOUS_DIR).exists(),
        "a fresh install leaves no previous generation behind"
    );
}

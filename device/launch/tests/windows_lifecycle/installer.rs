//! The installer: seeding, refusal and migration of the baseline generation.

use super::*;

/// NEW-1: a fresh tree with no baseline is installable when the installer ships a sidecar.
///
/// The installer seeds `<install>\baseline\current\` from the app it downloaded plus
/// `--seed-sidecar`, verifies the signature with its embedded key and the sha256, then starts the
/// service; health must serve from that seeded generation.
#[test]
#[ignore = "owns the real SummriseLaunch service; run elevated by exact name with --ignored"]
fn the_installer_seeds_a_missing_baseline_from_the_shipped_sidecar() {
    require_fixture_key();

    let fixture = Fixture::new("install-seed");
    let app = app_exe(&fixture.install);
    fs::copy(device_exe(), &app).expect("stage the downloaded app the installer will seed from");
    let sha = sha256_file(&app).expect("hash the downloaded app");
    let seed = fixture.root.join("seed-baseline.json");
    save_sidecar(&seed, &signed_sidecar(BASELINE_VERSION, "stable", &sha))
        .expect("write the sidecar the installer ships");
    assert!(
        !baseline_exe(&fixture.install).exists(),
        "the fixture tree starts with no baseline generation"
    );

    // No seed and no flat pair: the installer must refuse before it opens the service manager, so
    // nothing is registered and the exit is a failure, not a service that starts into NeedsHuman.
    let refused =
        install_product_service(&fixture.install, &fixture.data, fixture.port, None, None);
    let refused_stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(
        !refused.status.success(),
        "an unseeded tree must not install a service:\nstdout: {}\nstderr: {refused_stderr}",
        String::from_utf8_lossy(&refused.stdout)
    );
    assert!(
        refused_stderr.contains("--seed-sidecar"),
        "the refusal must name the flag that would have seeded it: {refused_stderr}"
    );
    assert!(
        !sc(&["query", SERVICE_NAME_FOR_PRODUCT]).status.success(),
        "a refused install must not register {SERVICE_NAME_FOR_PRODUCT}"
    );

    let service = ProductService;
    let output = install_product_service(
        &fixture.install,
        &fixture.data,
        fixture.port,
        Some(&seed),
        None,
    );
    assert!(
        output.status.success(),
        "--install-service could not seed a baseline:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    // `current` appeared with the generation names, and it is the pair the sidecar describes.
    assert_eq!(
        fs::read(baseline_exe(&fixture.install)).expect("read the seeded current binary"),
        fs::read(&app).expect("read the downloaded app"),
        "the seeded binary is the installer's downloaded app"
    );
    let current =
        load_sidecar(&baseline_sidecar(&fixture.install)).expect("read the seeded current sidecar");
    assert_eq!(current.version, BASELINE_VERSION);
    assert_eq!(current.sha256, sha);
    assert_eq!(
        sha256_file(&baseline_exe(&fixture.install)).expect("hash the seeded current binary"),
        sha,
        "the seeded generation hashes to its sidecar"
    );

    // And the service boots it: the seeded generation is a supervised app, not just two files.
    fixture.wait_healthy_version(BASELINE_VERSION);

    drop(service);
    fixture.wait_health_down();
    let root = fixture.root.clone();
    drop(fixture);
    assert!(
        !root.exists(),
        "the temporary install tree survived cleanup: {}",
        root.display()
    );
}

/// C1, the refusal half: `--seed-sidecar` is the launcher key's job. A sidecar signed with the
/// release key (the tool the operator uses for release documents) must be refused by name, before
/// the service manager is opened, and the message must point at the launcher key rather than read
/// as a corrupt signature.
#[test]
#[ignore = "owns the real SummriseLaunch service; run elevated by exact name with --ignored"]
fn the_installer_refuses_a_seed_signed_with_the_release_key() {
    require_fixture_key();

    let fixture = Fixture::new("install-seed-release-key");
    let app = app_exe(&fixture.install);
    fs::copy(device_exe(), &app).expect("stage the downloaded app the installer will seed from");
    let sha = sha256_file(&app).expect("hash the downloaded app");
    let seed = fixture.root.join("seed-release.json");
    save_sidecar(
        &seed,
        &release_signed_sidecar(BASELINE_VERSION, "stable", &sha),
    )
    .expect("write a sidecar signed with the release key");

    let output = install_product_service(
        &fixture.install,
        &fixture.data,
        fixture.port,
        Some(&seed),
        None,
    );
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(
        !output.status.success(),
        "a release-key-signed seed must not install:\nstdout: {}\nstderr: {stderr}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        stderr.contains("launcher key"),
        "the refusal must say which key owns the seed: {stderr}"
    );
    assert!(
        stderr.contains("SUMMRISE_LAUNCHER_PUBKEY"),
        "the refusal must name the build-time variable that carries the launcher key: {stderr}"
    );
    assert!(
        !baseline_exe(&fixture.install).exists(),
        "a refused seed must not create a current generation"
    );
    assert!(
        !sc(&["query", SERVICE_NAME_FOR_PRODUCT]).status.success(),
        "a refused install must not register {SERVICE_NAME_FOR_PRODUCT}"
    );

    let root = fixture.root.clone();
    drop(fixture);
    assert!(
        !root.exists(),
        "the temporary install tree survived cleanup: {}",
        root.display()
    );
}
/// NEW-1: the pre-generation flat pair (`baseline\summrise-device.exe` + `summrise-device.json`)
/// migrates into `baseline\current\` (renaming the sidecar to `baseline.json`) instead of leaving an
/// upgraded install with no bootable generation.
#[test]
fn the_installer_migrates_the_pre_generation_flat_baseline_pair() {
    require_fixture_key();

    let dir = TempDir::new("install-migrate");
    let install = dir.join("install");
    fs::create_dir_all(baseline_dir(&install)).expect("create the baseline directory");
    fs::copy(device_exe(), flat_exe(&install)).expect("write the flat binary");
    let sha = sha256_file(&flat_exe(&install)).expect("hash the flat binary");
    save_sidecar(
        &flat_sidecar(&install),
        &signed_sidecar(BASELINE_VERSION, "stable", &sha),
    )
    .expect("write the flat sidecar");

    let outcome = ensure_baseline(&install, None, FIXTURE_LAUNCHER_PUBKEY_HEX, false)
        .expect("a flat pair migrates without a seed sidecar");

    assert_eq!(outcome, BaselineInstall::Migrated);
    assert_eq!(
        sha256_file(&baseline_exe(&install)).expect("hash the migrated current binary"),
        sha,
        "`current` holds the flat pair's bytes"
    );
    let current =
        load_sidecar(&baseline_sidecar(&install)).expect("read the migrated current sidecar");
    assert_eq!(current.version, BASELINE_VERSION);
    assert_eq!(current.sha256, sha);
    assert!(
        flat_exe(&install).is_file() && flat_sidecar(&install).is_file(),
        "migration copies the flat pair; it does not delete it"
    );
}

//! The release artifact's tests: staging, the versioned layout, and the key.

use super::*;

fn paths(dir: &TempDir) -> (PathBuf, PathBuf, PathBuf) {
    let install = dir.join("install");
    (
        install.clone(),
        staged_exe_path(&install),
        staged_sidecar_path(&install),
    )
}

fn assert_nothing_staged(dir: &TempDir, staged: &Path, sidecar: &Path) {
    assert!(!staged.exists(), "no artifact may be staged on a refusal");
    assert!(!sidecar.exists(), "no sidecar may be written on a refusal");
    assert!(
        !dir.join("install").exists(),
        "a refusal must not even create the install directory"
    );
}

#[test]
fn a_valid_artifact_is_staged_and_its_sidecar_verifies_in_the_launcher() {
    let dir = TempDir::new("stage-valid");
    let (install, staged, sidecar_path) = paths(&dir);
    let key = signing_key();
    let bytes = b"the release bytes";
    let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");

    stage(bytes, &manifest, &key.verifying_key(), &install).expect("a valid release stages");

    assert_eq!(fs::read(&staged).expect("the artifact is readable"), bytes);
    let sidecar: LauncherSidecar =
        serde_json::from_slice(&fs::read(&sidecar_path).expect("the sidecar is readable"))
            .expect("the launcher's Sidecar reads what the stager wrote");
    assert_eq!(sidecar.version, "2.0.3");
    assert_eq!(sidecar.channel, "stable");
    assert_eq!(sidecar.sha256, manifest.sha256);
    assert_eq!(sidecar.signature, manifest.signature);
    assert_eq!(
        launcher_verify(&sidecar, &key.verifying_key()),
        Ok(()),
        "the launcher must accept the sidecar the stager wrote"
    );
}

#[test]
fn a_bad_signature_stages_nothing() {
    let dir = TempDir::new("stage-bad-signature");
    let (install, staged, sidecar_path) = paths(&dir);
    let key = signing_key();
    let bytes = b"the release bytes";
    let mut manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");
    manifest.signature = "00".repeat(64);

    let result = stage(bytes, &manifest, &key.verifying_key(), &install);

    assert!(matches!(result, Err(StageError::Signature)), "{result:?}");
    assert_nothing_staged(&dir, &staged, &sidecar_path);
}

#[test]
fn a_sha_mismatch_stages_nothing() {
    let dir = TempDir::new("stage-bad-sha");
    let (install, staged, sidecar_path) = paths(&dir);
    let key = signing_key();
    let manifest = manifest_for("2.0.3", "stable", b"expected bytes", &key, "2.0.0");

    let result = stage(b"tampered bytes", &manifest, &key.verifying_key(), &install);

    assert!(matches!(result, Err(StageError::Sha)), "{result:?}");
    assert_nothing_staged(&dir, &staged, &sidecar_path);
}

/// A mismatch must not move the pointer the launcher boots from: the refusal happens before the
/// supervisor is asked, so `current.txt` still names the version that is serving.
#[test]
fn a_sha_mismatch_leaves_the_current_pointer_alone() {
    let dir = TempDir::new("stage-bad-sha-pointer");
    let (install, staged, sidecar_path) = paths(&dir);
    fs::create_dir_all(install.join("versions").join("0.3.292"))
        .expect("the versioned layout exists");
    fs::write(install.join(CURRENT_POINTER), "0.3.292").expect("the old pointer is written");
    let key = signing_key();
    let manifest = manifest_for("2.0.3", "stable", b"expected bytes", &key, "2.0.0");

    let result = stage(b"tampered bytes", &manifest, &key.verifying_key(), &install);

    assert!(matches!(result, Err(StageError::Sha)), "{result:?}");
    assert_eq!(
        fs::read_to_string(install.join(CURRENT_POINTER)).expect("read the pointer"),
        "0.3.292",
        "a refused pair must leave the pointer naming the serving version"
    );
    assert!(!staged.exists(), "no artifact may be staged on a refusal");
    assert!(
        !sidecar_path.exists(),
        "no sidecar may be written on a refusal"
    );
}

#[test]
fn a_version_below_min_version_is_refused() {
    let dir = TempDir::new("stage-min-version");
    let (install, staged, sidecar_path) = paths(&dir);
    let key = signing_key();
    let bytes = b"the release bytes";
    let manifest = manifest_for("2.0.2", "stable", bytes, &key, "2.0.3");

    let result = stage(bytes, &manifest, &key.verifying_key(), &install);

    assert!(matches!(result, Err(StageError::Version)), "{result:?}");
    assert_nothing_staged(&dir, &staged, &sidecar_path);
}

#[test]
fn a_version_equal_to_min_version_is_allowed() {
    let dir = TempDir::new("stage-min-equal");
    let (install, _, _) = paths(&dir);
    let key = signing_key();
    let bytes = b"the release bytes";
    let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.3");

    stage(bytes, &manifest, &key.verifying_key(), &install)
        .expect("minVersion is the oldest version allowed, not the newest refused");
}

#[test]
fn a_malformed_min_version_is_refused() {
    let dir = TempDir::new("stage-min-shape");
    let (install, staged, sidecar_path) = paths(&dir);
    let key = signing_key();
    let bytes = b"the release bytes";
    let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0");

    let result = stage(bytes, &manifest, &key.verifying_key(), &install);

    assert!(matches!(result, Err(StageError::Version)), "{result:?}");
    assert_nothing_staged(&dir, &staged, &sidecar_path);
}

#[test]
fn a_version_that_escapes_the_install_is_a_path_error() {
    let key = signing_key();
    let bytes = b"the release bytes";

    for (index, version) in [
        "../evil",
        "..\\evil",
        "2.0.3/evil",
        "2.0.3\\evil",
        "2.0.3..evil",
        "..",
    ]
    .into_iter()
    .enumerate()
    {
        let dir = TempDir::new(&format!("stage-path-{index}"));
        let (install, staged, sidecar_path) = paths(&dir);
        let manifest = manifest_for(version, "stable", bytes, &key, "0.0.1");

        let result = stage(bytes, &manifest, &key.verifying_key(), &install);

        assert!(
            matches!(result, Err(StageError::Path)),
            "{version:?} must be a Path refusal, got {result:?}"
        );
        assert_nothing_staged(&dir, &staged, &sidecar_path);
    }
}

#[test]
fn a_version_that_is_not_a_plain_x_y_z_is_a_path_error() {
    let key = signing_key();
    let bytes = b"the release bytes";

    for (index, version) in [
        "", "2", "2.0", "2.0.3.4", "v2.0.3", "+2.0.3", "2.0.x", "2.0.-1", " 2.0.3", "2.0.3 ",
    ]
    .into_iter()
    .enumerate()
    {
        let dir = TempDir::new(&format!("stage-shape-{index}"));
        let (install, staged, sidecar_path) = paths(&dir);
        let manifest = manifest_for(version, "stable", bytes, &key, "0.0.1");

        let result = stage(bytes, &manifest, &key.verifying_key(), &install);

        assert!(
            matches!(result, Err(StageError::Path)),
            "{version:?} must be a Path refusal, got {result:?}"
        );
        assert_nothing_staged(&dir, &staged, &sidecar_path);
    }
}

#[test]
fn a_prerelease_version_is_refused_in_phase_1() {
    let dir = TempDir::new("stage-prerelease");
    let (install, staged, sidecar_path) = paths(&dir);
    let key = signing_key();
    let bytes = b"the release bytes";
    let manifest = manifest_for("2.0.3-rc.1", "canary", bytes, &key, "2.0.0");

    let result = stage(bytes, &manifest, &key.verifying_key(), &install);

    assert!(
        matches!(result, Err(StageError::Path)),
        "phase 1 is strict x.y.z, got {result:?}"
    );
    assert_nothing_staged(&dir, &staged, &sidecar_path);
}

#[test]
fn an_unknown_channel_is_refused() {
    let key = signing_key();
    let bytes = b"the release bytes";

    for (index, channel) in ["beta", "stable ", "STABLE", ""].into_iter().enumerate() {
        let dir = TempDir::new(&format!("stage-channel-{index}"));
        let (install, staged, sidecar_path) = paths(&dir);
        let manifest = manifest_for("2.0.3", channel, bytes, &key, "2.0.0");

        let result = stage(bytes, &manifest, &key.verifying_key(), &install);

        assert!(
            matches!(result, Err(StageError::Channel)),
            "{channel:?} must be a Channel refusal, got {result:?}"
        );
        assert_nothing_staged(&dir, &staged, &sidecar_path);
    }
}

#[test]
fn the_channel_is_part_of_the_signature() {
    let dir = TempDir::new("stage-channel-signature");
    let (install, staged, sidecar_path) = paths(&dir);
    let key = signing_key();
    let bytes = b"the release bytes";
    let mut manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");
    // Both channels are valid; only the signed one may be accepted.
    manifest.channel = "canary".to_owned();

    let result = stage(bytes, &manifest, &key.verifying_key(), &install);

    assert!(
        matches!(result, Err(StageError::Signature)),
        "moving a release between valid channels must break the signature: {result:?}"
    );
    assert_nothing_staged(&dir, &staged, &sidecar_path);
}

#[test]
fn the_signature_is_checked_before_the_digest_and_the_version() {
    let key = signing_key();

    // A forged signature wins over a wrong digest and a below-minimum version: the signature is
    // the gate, and the order is what makes the error honest.
    let dir = TempDir::new("stage-order-signature");
    let (install, staged, sidecar_path) = paths(&dir);
    let mut manifest = manifest_for("2.0.2", "stable", b"expected", &key, "9.9.9");
    manifest.signature = "00".repeat(64);
    let result = stage(b"tampered", &manifest, &key.verifying_key(), &install);
    assert!(matches!(result, Err(StageError::Signature)), "{result:?}");
    assert_nothing_staged(&dir, &staged, &sidecar_path);

    // A genuine signature over a digest that does not match the bytes wins over the version:
    // the bytes are verified before the version policy is consulted.
    let dir = TempDir::new("stage-order-sha");
    let (install, staged, sidecar_path) = paths(&dir);
    let manifest = manifest_for("2.0.2", "stable", b"expected", &key, "9.9.9");
    let result = stage(b"tampered", &manifest, &key.verifying_key(), &install);
    assert!(matches!(result, Err(StageError::Sha)), "{result:?}");
    assert_nothing_staged(&dir, &staged, &sidecar_path);
}

#[test]
fn staging_overwrites_a_previous_pair() {
    let dir = TempDir::new("stage-overwrite");
    let (install, staged, sidecar_path) = paths(&dir);
    fs::create_dir_all(staged.parent().expect("the staged path has a parent"))
        .expect("the fixture directory is creatable");
    fs::write(&staged, b"an older artifact").expect("the old artifact is writable");
    fs::write(&sidecar_path, b"{\"version\":\"1.0.0\"}").expect("the old sidecar is writable");
    let key = signing_key();
    let bytes = b"the new artifact";
    let manifest = manifest_for("2.0.4", "canary", bytes, &key, "2.0.0");

    stage(bytes, &manifest, &key.verifying_key(), &install)
        .expect("a valid release replaces the pair");

    assert_eq!(fs::read(&staged).expect("the artifact is readable"), bytes);
    let sidecar: LauncherSidecar =
        serde_json::from_slice(&fs::read(&sidecar_path).expect("the sidecar is readable"))
            .expect("the replacement is a launcher sidecar");
    assert_eq!(sidecar.version, "2.0.4");
    assert_eq!(sidecar.channel, "canary");
}

#[test]
fn staging_writes_only_the_canonical_pair_under_the_install() {
    let dir = TempDir::new("stage-paths-not-an-input");
    let install = dir.join("install");
    // The artifact lives nowhere near the install: `stage` reads it, and the only writes it can
    // perform are the two names below.
    let artifact = dir.join("download/summrise-device.new.exe");
    fs::create_dir_all(
        artifact
            .parent()
            .expect("the download directory has a parent"),
    )
    .expect("the download directory is creatable");
    let key = signing_key();
    let bytes = b"the downloaded artifact";
    fs::write(&artifact, bytes).expect("the fixture artifact is writable");
    let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");

    stage(bytes, &manifest, &key.verifying_key(), &install).expect("a valid release stages");

    let mut names: Vec<String> = fs::read_dir(&install)
        .expect("the install exists after a successful stage")
        .map(|entry| {
            entry
                .expect("the install entry is readable")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    assert_eq!(
        names,
        [STAGED_EXE.to_owned(), STAGED_SIDECAR.to_owned()],
        "the stager may write the staged pair and nothing else"
    );
    assert_eq!(
        fs::read(&artifact).expect("the artifact is still readable"),
        bytes,
        "the source artifact is read, never a destination"
    );
    assert!(
        !swap_request_path(&install).exists(),
        "asking the supervisor to swap is a separate step; a stage is not a swap"
    );
}

/// The entries of `versions/`, or none when the directory does not exist.
fn version_names(install: &Path) -> Vec<String> {
    match fs::read_dir(install.join("versions")) {
        Ok(entries) => {
            let mut names: Vec<String> = entries
                .map(|entry| {
                    entry
                        .expect("the version entry is readable")
                        .file_name()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect();
            names.sort();
            names
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => panic!("cannot list versions/: {error}"),
    }
}

#[test]
fn a_pointer_managed_install_stages_into_a_version_directory() {
    let dir = TempDir::new("stage-versioned");
    let install = pointer_install(&dir, "1.0.0");
    let key = signing_key();
    let bytes = b"the release bytes";
    let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");

    let released = stage(bytes, &manifest, &key.verifying_key(), &install)
        .expect("a pointer-managed install stages");

    let version_dir = install.join("versions").join("2.0.3");
    assert_eq!(
        fs::read(version_dir.join("summrise-device.exe")).expect("the version exe is readable"),
        bytes,
        "the verified artifact is the version directory's exe"
    );
    let sidecar: LauncherSidecar = serde_json::from_slice(
        &fs::read(version_dir.join("summrise-device.json"))
            .expect("the version sidecar is readable"),
    )
    .expect("the launcher's Sidecar reads what the stager wrote");
    assert_eq!(sidecar.version, "2.0.3");
    assert_eq!(sidecar.sha256, manifest.sha256);
    assert_eq!(
        launcher_verify(&sidecar, &key.verifying_key()),
        Ok(()),
        "the launcher must accept the sidecar the stager wrote"
    );
    assert_eq!(released.version, "2.0.3");
    assert_eq!(released.sha256, manifest.sha256);
    assert!(
        !install.join(STAGED_EXE).exists() && !install.join(STAGED_SIDECAR).exists(),
        "the versioned layout does not write the legacy flat pair"
    );
    assert_eq!(
        fs::read_to_string(install.join("current.txt")).expect("the pointer is readable"),
        "1.0.0\n",
        "staging is not a switch: the pointer stays where it was"
    );
    assert_eq!(
        version_names(&install),
        ["2.0.3".to_owned()],
        "a completed stage leaves no half-version behind"
    );
}

#[test]
fn a_failed_launcher_copy_does_not_block_a_later_verified_stage() {
    struct NoProbe;
    impl summrise_launch::VersionProbe for NoProbe {
        fn probe(
            &self,
            _: &summrise_launch::Config,
            _: &summrise_launch::Version,
        ) -> Result<(), String> {
            panic!("a failed launcher copy must not reach the health probe");
        }
    }

    let dir = TempDir::new("stage-after-launcher-copy-failure");
    let install = pointer_install(&dir, "1.0.0");
    let key = signing_key();
    let bytes = b"release bytes";
    let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");
    let old_dir = version_dir(&install, "1.0.0");
    fs::create_dir_all(&old_dir).unwrap();
    fs::write(old_dir.join(APP_EXE), b"the running build").unwrap();
    let old_manifest = manifest_for("1.0.0", "stable", b"the running build", &key, "1.0.0");
    let old_sidecar = LauncherSidecar {
        version: old_manifest.version,
        channel: old_manifest.channel,
        sha256: old_manifest.sha256,
        signature: old_manifest.signature,
    };
    let old_sidecar_path = old_dir.join(VERSION_SIDECAR);
    fs::write(&old_sidecar_path, serde_json::to_vec(&old_sidecar).unwrap()).unwrap();
    fs::write(install.join(CURRENT_POINTER), b"versions/1.0.0\r\n").unwrap();
    let previous = install.join("previous.txt");
    fs::write(&previous, b"0.9.0\n").unwrap();
    let data = install.join("data");
    fs::create_dir_all(&data).unwrap();
    let live_data = data.join("live.bin");
    fs::write(&live_data, b"live data\0sentinel").unwrap();

    let external = dir.join("external");
    fs::create_dir_all(&external).unwrap();
    let source = external.join(APP_EXE);
    let source_sidecar = external.join(VERSION_SIDECAR);
    fs::write(&source, bytes).unwrap();
    let sidecar = LauncherSidecar {
        version: manifest.version.clone(),
        channel: manifest.channel.clone(),
        sha256: manifest.sha256.clone(),
        signature: manifest.signature.clone(),
    };
    fs::write(&source_sidecar, serde_json::to_vec(&sidecar).unwrap()).unwrap();
    let pair = summrise_launch::validate_staged_pair(
        &source,
        &source_sidecar,
        &hex_encode(key.verifying_key().as_bytes()),
    )
    .expect("the external candidate passes genuine launcher validation");
    let sentinels = [
        old_dir.join(APP_EXE),
        old_sidecar_path,
        install.join(CURRENT_POINTER),
        previous,
        live_data,
        source_sidecar,
    ]
    .map(|path| {
        let bytes = fs::read(&path).unwrap();
        (path, bytes)
    });
    fs::remove_file(&source).unwrap();
    let config = summrise_launch::Config {
        install: install.clone(),
        data,
        port: 7_737,
    };
    let error = summrise_launch::prepare_version(&config, "2.0.3", &pair, &NoProbe)
        .expect_err("the source disappeared after validation");
    assert!(error.contains("copy"), "{error}");

    // Reach the real verified device stage: a leftover partial directory must not block it.
    let released = stage(bytes, &manifest, &key.verifying_key(), &install)
        .expect("a verified download must recover after the launcher copy failed");
    assert_eq!(released.version, "2.0.3");
    assert_eq!(released.sha256, manifest.sha256);
    match released.staged {
        Staged::Version { dir, sidecar } => {
            assert_eq!(dir, version_dir(&install, "2.0.3"));
            assert_eq!(sidecar, version_sidecar_path(&install, "2.0.3"));
            assert_eq!(fs::read(dir.join(APP_EXE)).unwrap(), bytes);
            let staged: LauncherSidecar =
                serde_json::from_slice(&fs::read(sidecar).unwrap()).unwrap();
            assert_eq!(staged.version, "2.0.3");
            assert_eq!(staged.channel, "stable");
            assert_eq!(staged.sha256, manifest.sha256);
            assert_eq!(staged.signature, manifest.signature);
            assert_eq!(launcher_verify(&staged, &key.verifying_key()), Ok(()));
        }
        other => panic!("expected versioned staging, got {other:?}"),
    }
    assert_eq!(version_names(&install), ["1.0.0", "2.0.3"]);
    for (path, bytes) in &sentinels {
        assert_eq!(fs::read(path).unwrap(), *bytes, "{}", path.display());
    }
    assert!(!swap_request_path(&install).exists());
}

#[test]
fn a_second_identical_stage_reuses_the_version_directory() {
    let dir = TempDir::new("stage-versioned-reuse");
    let install = pointer_install(&dir, "1.0.0");
    let key = signing_key();
    let bytes = b"the release bytes";
    let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");

    let first = stage(bytes, &manifest, &key.verifying_key(), &install)
        .expect("the first stage writes the version");
    let second = stage(bytes, &manifest, &key.verifying_key(), &install)
        .expect("the same bytes may be staged again");

    assert_eq!(
        first, second,
        "the same version and digest is the same staged release"
    );
    assert_eq!(
        version_names(&install),
        ["2.0.3".to_owned()],
        "a re-stage reuses the directory instead of writing a second one"
    );
    assert_eq!(
        fs::read(install.join("versions/2.0.3/summrise-device.exe"))
            .expect("the version exe is readable"),
        bytes
    );
}

#[test]
fn a_refused_download_leaves_no_half_version() {
    let dir = TempDir::new("stage-versioned-bad-sha");
    let install = pointer_install(&dir, "1.0.0");
    let key = signing_key();
    let manifest = manifest_for("2.0.3", "stable", b"expected bytes", &key, "2.0.0");

    let result = stage(b"tampered bytes", &manifest, &key.verifying_key(), &install);

    assert!(matches!(result, Err(StageError::Sha)), "{result:?}");
    assert!(
        version_names(&install).is_empty(),
        "a refused download writes no version directory at all"
    );
    assert_eq!(
        fs::read_to_string(install.join("current.txt")).expect("the pointer is readable"),
        "1.0.0\n",
        "a refusal never moves the pointer"
    );
}

#[test]
fn an_existing_version_with_different_bytes_is_never_overwritten() {
    let dir = TempDir::new("stage-versioned-immutable");
    let install = pointer_install(&dir, "1.0.0");
    let key = signing_key();
    let original = b"the release bytes";
    let manifest = manifest_for("2.0.3", "stable", original, &key, "2.0.0");
    stage(original, &manifest, &key.verifying_key(), &install)
        .expect("the first stage writes the version");

    // The same version rebuilt with different bytes: a valid signature, but not the bytes that
    // are already installed. A version directory may be running, so it is never overwritten.
    let rebuilt = b"the rebuilt bytes";
    let rebuilt_manifest = manifest_for("2.0.3", "stable", rebuilt, &key, "2.0.0");
    let result = stage(rebuilt, &rebuilt_manifest, &key.verifying_key(), &install);

    assert!(
        matches!(result, Err(StageError::VersionConflict(_))),
        "different bytes at the same version must be refused: {result:?}"
    );
    assert_eq!(
        fs::read(install.join("versions/2.0.3/summrise-device.exe"))
            .expect("the installed version is readable"),
        original,
        "the installed version's bytes are untouched"
    );
    assert_eq!(version_names(&install), ["2.0.3".to_owned()]);
}

#[cfg(unix)]
#[test]
fn a_symlinked_version_directory_is_refused() {
    let dir = TempDir::new("stage-versioned-symlink");
    let install = pointer_install(&dir, "1.0.0");
    let target = dir.join("elsewhere");
    fs::create_dir_all(&target).expect("the link target is creatable");
    fs::create_dir_all(install.join(VERSIONS_DIR)).expect("versions/ is creatable");
    std::os::unix::fs::symlink(&target, install.join("versions").join("2.0.3"))
        .expect("the fixture link is creatable");
    let key = signing_key();
    let bytes = b"the release bytes";
    let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");

    let result = stage(bytes, &manifest, &key.verifying_key(), &install);

    assert!(
        matches!(result, Err(StageError::VersionConflict(_))),
        "a version directory may not be a link to somewhere else: {result:?}"
    );
    assert!(
        !target.join(APP_EXE).exists(),
        "the stager wrote nothing through the link"
    );
}

#[test]
fn a_valid_public_key_parses() {
    let key = signing_key();
    let hex = hex_encode(&key.verifying_key().to_bytes());
    assert_eq!(parse_pubkey(&hex), Ok(key.verifying_key()));
}

#[test]
fn a_malformed_public_key_is_named_as_such() {
    for hex in ["", "zz", "0011", "00", &"0".repeat(63)] {
        assert_eq!(parse_pubkey(hex), Err(KeyError::BadKey), "{hex:?}");
    }
}

#[test]
fn the_placeholder_key_is_refused_by_name_without_panicking() {
    assert_eq!(
        parse_pubkey(PLACEHOLDER_RELEASE_PUBKEY_HEX),
        Err(KeyError::Placeholder),
        "a placeholder build must say so, not report a malformed key"
    );
    assert_eq!(
        parse_pubkey(&PLACEHOLDER_RELEASE_PUBKEY_HEX.to_uppercase()),
        Err(KeyError::Placeholder),
        "the refusal does not depend on hex case"
    );

    match option_env!("SUMMRISE_RELEASE_PUBKEY") {
        None => assert_eq!(
            release_pubkey(),
            Err(KeyError::Placeholder),
            "an unconfigured build fails closed instead of panicking"
        ),
        Some(_) => {
            // The seam test below covers the configured case.
        }
    }
}

#[test]
fn the_build_time_key_seam_is_what_the_binary_embeds() {
    match option_env!("SUMMRISE_RELEASE_PUBKEY") {
        Some(key) => {
            assert_eq!(RELEASE_PUBKEY_HEX, key);
            assert!(release_pubkey().is_ok(), "the configured key parses");
        }
        None => {
            assert_eq!(RELEASE_PUBKEY_HEX, PLACEHOLDER_RELEASE_PUBKEY_HEX);
            assert_eq!(release_pubkey(), Err(KeyError::Placeholder));
        }
    }
}

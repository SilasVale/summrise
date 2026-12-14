use super::*;

#[test]
fn existing_version_preflight_conflicting_sidecar_preserves_correct_retry() {
    struct NoProbe;
    impl VersionProbe for NoProbe {
        fn probe(&self, _: &Config, _: &Version) -> Result<(), String> {
            panic!("a refused sidecar must not reach the probe");
        }
    }
    struct CompleteProbe(std::cell::Cell<u32>);
    impl VersionProbe for CompleteProbe {
        fn probe(&self, _: &Config, version: &Version) -> Result<(), String> {
            assert_eq!(fs::read(&version.exe).unwrap(), b"original build");
            let sidecar = load_sidecar(&version.sidecar_path).unwrap();
            assert_eq!(sidecar.version, "0.3.274");
            assert_eq!(sidecar.sha256, sha256_bytes(b"original build"));
            self.0.set(self.0.get() + 1);
            Ok(())
        }
    }

    let tmp = TempDir::new("existing-preflight-conflict");
    let original = TempDir::new("existing-preflight-original");
    let candidate = TempDir::new("existing-preflight-candidate");
    let install = install_dir(&tmp, "install");
    let old = write_version(&install, "0.3.271", b"running build");
    let previous = write_version(&install, "0.3.270", b"rollback build");
    let config = config_for(&install);
    fs::create_dir_all(&config.data).unwrap();
    let data = config.data.join("live.bin");
    fs::write(&data, b"live data\0sentinel").unwrap();
    fs::write(current_pointer(&install), b"versions/0.3.271\r\n").unwrap();
    fs::write(previous_pointer(&install), b"0.3.270\n").unwrap();
    let (a_exe, a_sidecar, pair_a) = stage_candidate(&original, "0.3.274", b"original build");
    let (b_exe, b_sidecar, pair_b) = stage_candidate(&candidate, "0.3.274", b"different build");
    let target = version_dir(&install, "0.3.274");
    fs::create_dir_all(&target).unwrap();
    let target_sidecar = version_sidecar(&install, "0.3.274");
    fs::copy(&a_sidecar, &target_sidecar).unwrap();
    let sentinels = [
        old.exe,
        old.sidecar_path,
        previous.exe,
        previous.sidecar_path,
        current_pointer(&install),
        previous_pointer(&install),
        data,
        target_sidecar,
        a_exe,
        a_sidecar,
        b_exe,
        b_sidecar,
    ]
    .map(|path| {
        let bytes = fs::read(&path).unwrap();
        (path, bytes)
    });
    let entries = || {
        let mut names: Vec<_> = fs::read_dir(&target)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        names
    };
    let before_entries = entries();

    let error = install_version(&config, "0.3.274", &pair_b, &NoProbe)
        .expect_err("a different signed sidecar must be refused");
    assert!(error.contains("different sidecar"), "{error}");
    assert!(
        !version_exe(&install, "0.3.274").exists(),
        "sidecar refusal must preserve executable absence for a correct retry"
    );
    assert_eq!(entries(), before_entries);
    for (path, bytes) in &sentinels {
        assert_eq!(fs::read(path).unwrap(), *bytes, "{}", path.display());
    }

    let probe = CompleteProbe(std::cell::Cell::new(0));
    let version = prepare_version(&config, "0.3.274", &pair_a, &probe)
        .expect("the original pair must repair the partial install without manual cleanup");
    assert_eq!(version.name, "0.3.274");
    assert_eq!(probe.0.get(), 1);
    let mut expected: Vec<std::ffi::OsString> = vec![APP_EXE.into(), VERSION_SIDECAR.into()];
    expected.sort();
    assert_eq!(entries(), expected);
    for (path, bytes) in &sentinels {
        assert_eq!(fs::read(path).unwrap(), *bytes, "{}", path.display());
    }
}

#[test]
fn existing_version_preflight_malformed_sidecar_preserves_state() {
    struct NoProbe;
    impl VersionProbe for NoProbe {
        fn probe(&self, _: &Config, _: &Version) -> Result<(), String> {
            panic!("malformed metadata must not reach the probe");
        }
    }
    let tmp = TempDir::new("existing-preflight-malformed");
    let candidate = TempDir::new("existing-preflight-malformed-candidate");
    let install = install_dir(&tmp, "install");
    let old = write_version(&install, "0.3.271", b"running build");
    let previous = write_version(&install, "0.3.270", b"rollback build");
    let config = config_for(&install);
    fs::create_dir_all(&config.data).unwrap();
    let data = config.data.join("live.bin");
    fs::write(&data, b"live data\0sentinel").unwrap();
    fs::write(current_pointer(&install), b"versions/0.3.271\r\n").unwrap();
    fs::write(previous_pointer(&install), b"0.3.270\n").unwrap();
    let (exe, sidecar, pair) = stage_candidate(&candidate, "0.3.274", b"original build");
    let target = version_dir(&install, "0.3.274");
    fs::create_dir_all(&target).unwrap();
    let target_sidecar = version_sidecar(&install, "0.3.274");
    fs::write(&target_sidecar, b"{not-json").unwrap();
    let sentinels = [
        old.exe,
        old.sidecar_path,
        previous.exe,
        previous.sidecar_path,
        current_pointer(&install),
        previous_pointer(&install),
        data,
        target_sidecar,
        exe,
        sidecar,
    ]
    .map(|path| {
        let bytes = fs::read(&path).unwrap();
        (path, bytes)
    });
    let entries = || {
        let mut names: Vec<_> = fs::read_dir(&target)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        names
    };
    let before_entries = entries();

    for _ in 0..2 {
        let error = install_version(&config, "0.3.274", &pair, &NoProbe)
            .expect_err("malformed metadata remains an error on retry");
        assert!(
            error.contains("existing sidecar") && error.contains("unusable"),
            "{error}"
        );
        assert!(
            !version_exe(&install, "0.3.274").exists(),
            "malformed-sidecar refusal must preserve executable absence"
        );
        assert_eq!(entries(), before_entries);
        for (path, bytes) in &sentinels {
            assert_eq!(fs::read(path).unwrap(), *bytes, "{}", path.display());
        }
    }
}

#[test]
fn existing_version_preflight_version_only_conflict_preserves_state() {
    struct NoProbe;
    impl VersionProbe for NoProbe {
        fn probe(&self, _: &Config, _: &Version) -> Result<(), String> {
            panic!("a version-only metadata conflict must not reach the probe");
        }
    }
    let tmp = TempDir::new("existing-preflight-version-only");
    let candidate = TempDir::new("existing-preflight-version-candidate");
    let install = install_dir(&tmp, "install");
    let old = write_version(&install, "0.3.271", b"running build");
    let previous = write_version(&install, "0.3.270", b"rollback build");
    let config = config_for(&install);
    fs::create_dir_all(&config.data).unwrap();
    let data = config.data.join("live.bin");
    fs::write(&data, b"live data\0sentinel").unwrap();
    fs::write(current_pointer(&install), b"versions/0.3.271\r\n").unwrap();
    fs::write(previous_pointer(&install), b"0.3.270\n").unwrap();
    let (exe, sidecar, pair) = stage_candidate(&candidate, "0.3.274", b"original build");
    let target = version_dir(&install, "0.3.274");
    fs::create_dir_all(&target).unwrap();
    let target_sidecar = version_sidecar(&install, "0.3.274");
    save_sidecar(
        &target_sidecar,
        &sidecar_for("0.3.273", b"original build", &signing_key()),
    )
    .unwrap();
    let sentinels = [
        old.exe,
        old.sidecar_path,
        previous.exe,
        previous.sidecar_path,
        current_pointer(&install),
        previous_pointer(&install),
        data,
        target_sidecar,
        exe,
        sidecar,
    ]
    .map(|path| {
        let bytes = fs::read(&path).unwrap();
        (path, bytes)
    });
    let error = prepare_version(&config, "0.3.274", &pair, &NoProbe)
        .expect_err("equal digests do not permit different sidecar versions");
    assert!(error.contains("different sidecar"), "{error}");
    assert!(!version_exe(&install, "0.3.274").exists());
    let names: Vec<_> = fs::read_dir(&target)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, [std::ffi::OsString::from(VERSION_SIDECAR)]);
    for (path, bytes) in &sentinels {
        assert_eq!(fs::read(path).unwrap(), *bytes, "{}", path.display());
    }
}

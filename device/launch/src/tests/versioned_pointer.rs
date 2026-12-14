use super::*;

#[test]
fn a_pointer_naming_a_version_directory_makes_that_directory_the_app() {
    let tmp = TempDir::new("pointer-locate");
    let install = install_dir(&tmp, "install");
    write_version(&install, "0.3.274", b"the 0.3.274 build");

    for spelled in ["versions/0.3.274\n", "0.3.274\n", "versions\\0.3.274\r\n"] {
        fs::write(current_pointer(&install), spelled).expect("write the pointer");
        let app = locate_app(&install).expect("the pointer resolves");
        assert_eq!(
            app.exe(),
            version_exe(&install, "0.3.274"),
            "{spelled:?} must name versions/0.3.274"
        );
        assert_eq!(app.sidecar().version, "0.3.274");
        assert!(!app.is_legacy());
    }
}

#[test]
fn a_missing_pointer_falls_back_to_the_flat_app() {
    let tmp = TempDir::new("pointer-legacy");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Current, "0.3.271", b"legacy bytes");
    fs::write(app_exe(&install), b"legacy bytes").expect("copy the flat app");
    assert!(
        !current_pointer(&install).exists(),
        "an un-migrated install has no pointer"
    );

    let app = locate_app(&install).expect("the legacy install still resolves");
    assert_eq!(app.exe(), app_exe(&install));
    assert_eq!(app.sidecar().version, "0.3.271");
    assert!(app.is_legacy());
}

#[test]
fn a_pointer_naming_a_missing_version_directory_is_refused_not_silently_ignored() {
    let tmp = TempDir::new("pointer-missing-version");
    let install = install_dir(&tmp, "install");
    fs::write(current_pointer(&install), "0.3.274\n").expect("write the pointer");
    fs::write(app_exe(&install), b"a stale flat app").expect("copy the flat app");

    let error = locate_app(&install).expect_err("a named but missing version is not the flat app");
    assert!(error.contains("0.3.274"), "{error}");
    assert!(
        error.contains("missing") || error.contains("version directory"),
        "{error}"
    );
}

#[cfg(unix)]
#[test]
fn a_version_directory_that_is_a_symlink_is_refused() {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new("pointer-symlink");
    let install = install_dir(&tmp, "install");
    let real = tmp.path().join("real-version");
    fs::create_dir_all(&real).expect("the real version directory");
    fs::write(real.join(APP_EXE), b"redirected bytes").expect("the real exe");
    save_sidecar(
        &real.join(VERSION_SIDECAR),
        &sidecar_for("0.3.274", b"redirected bytes", &signing_key()),
    )
    .expect("the real sidecar");
    fs::create_dir_all(versions_dir(&install)).expect("versions dir");
    symlink(&real, version_dir(&install, "0.3.274")).expect("the link");
    fs::write(current_pointer(&install), "0.3.274\n").expect("the pointer");

    let error = locate_app(&install).expect_err("a linked version directory is not a version");
    assert!(error.contains("symbolic link"), "{error}");
}

#[test]
fn a_pointer_that_escapes_the_versions_directory_is_refused() {
    let tmp = TempDir::new("pointer-escape");
    let install = install_dir(&tmp, "install");
    for spelled in [
        "../outside\n",
        "versions/../outside\n",
        "/etc/passwd\n",
        "\n",
    ] {
        fs::write(current_pointer(&install), spelled).expect("write the pointer");
        let error = locate_app(&install).expect_err("an escaping pointer is unusable");
        assert!(
            error.contains("current.txt"),
            "{spelled:?} must be refused as a pointer: {error}"
        );
    }
}

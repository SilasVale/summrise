//! Linux-runnable contract for the std-only VERSIONINFO helpers.
//!
//! A build script is not part of any test harness, so the shared file is `include!`d here and its
//! pure version/resource functions are exercised on every host — including Linux, where the
//! emitter itself is a no-op.

include!("../../build/versioninfo.rs");

#[test]
fn release_version_normalizes_to_four_numeric_parts() {
    assert_eq!(parse_version_core("2.0.43"), Some([2, 0, 43, 0]));
}

#[test]
fn prerelease_metadata_uses_the_semver_core_with_zero_revision() {
    assert_eq!(parse_version_core("2.0.43-alpha.4"), Some([2, 0, 43, 0]));
    assert_eq!(parse_version_core("2.0.43+build.7"), Some([2, 0, 43, 0]));
    assert_eq!(parse_version_core("v2.0.43-rc.1"), Some([2, 0, 43, 0]));
}

#[test]
fn invalid_or_empty_release_env_falls_back_to_package_version() {
    assert_eq!(
        resolve_version(None, "0.1.0"),
        ([0, 1, 0, 0], "0.1.0.0".to_string())
    );
    assert_eq!(
        resolve_version(Some(""), "0.1.0"),
        ([0, 1, 0, 0], "0.1.0.0".to_string())
    );
    assert_eq!(
        resolve_version(Some("not-a-version"), "0.1.0"),
        ([0, 1, 0, 0], "0.1.0.0".to_string())
    );
    assert_eq!(
        resolve_version(Some("2.0.43"), "0.1.0"),
        ([2, 0, 43, 0], "2.0.43.0".to_string())
    );
}

#[test]
fn rendered_resource_carries_file_and_product_version() {
    let rc = render_version_rc([2, 0, 43, 0], "2.0.43.0", "summrise-launch.exe");
    assert!(rc.contains("1 VERSIONINFO"), "{}", rc);
    assert!(rc.contains("FILEVERSION 2,0,43,0"), "{}", rc);
    assert!(rc.contains("PRODUCTVERSION 2,0,43,0"), "{}", rc);
    assert!(rc.contains("VALUE \"FileVersion\", \"2.0.43.0\""), "{}", rc);
    assert!(
        rc.contains("VALUE \"ProductVersion\", \"2.0.43.0\""),
        "{}",
        rc
    );
    assert!(
        rc.contains("VALUE \"OriginalFilename\", \"summrise-launch.exe\""),
        "{}",
        rc
    );
}

#[test]
fn rc_strings_escape_quotes_backslashes_and_controls() {
    assert_eq!(escape_rc_string("a\\b\"c"), "\"a\\\\b\\\"c\"");
    assert_eq!(escape_rc_string("a\nb"), "\"a\\nb\"");
}

/// The three executables that stamp VERSIONINFO are one policy: every package's build script is
/// the same documented include of `device/build/versioninfo.rs`. Editing one wrapper alone would
/// silently drift one executable's resource, so the wrappers are asserted byte-identical here.
#[test]
fn every_stamping_build_script_includes_the_one_shared_emitter() {
    let launch = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let device = launch.parent().expect("device/launch sits in device/");
    let shared = device.join("build/versioninfo.rs");
    assert!(
        shared.is_file(),
        "{} is the single emitter",
        shared.display()
    );
    let wrappers = [
        device.join("device/build.rs"),
        device.join("launch/build.rs"),
        device.join("helper/build.rs"),
    ];
    let sources: Vec<String> = wrappers
        .iter()
        .map(|path| {
            std::fs::read_to_string(path)
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
        })
        .collect();
    for (path, source) in wrappers.iter().zip(&sources) {
        assert!(
            source.contains("include!(\"../build/versioninfo.rs\")"),
            "{} must include the shared emitter, not carry its own copy",
            path.display()
        );
    }
    assert_eq!(
        sources[0], sources[1],
        "the device and launch build scripts drifted apart"
    );
    assert_eq!(
        sources[1], sources[2],
        "the launch and helper build scripts drifted apart"
    );
}

/// Byte-identical version policy: the same release version renders the same FILEVERSION,
/// PRODUCTVERSION, FileVersion and ProductVersion into all three executables; only
/// OriginalFilename is per-executable.
#[test]
fn the_three_executables_render_one_version_policy() {
    let (n, full) = resolve_version(Some("2.0.49"), "0.0.0");
    let rendered: Vec<String> = [
        "summrise-device.exe",
        "summrise-launch.exe",
        "summrise-helper.exe",
    ]
    .into_iter()
    .map(|filename| render_version_rc(n, &full, filename))
    .collect();
    for (rc, filename) in rendered.iter().zip([
        "summrise-device.exe",
        "summrise-launch.exe",
        "summrise-helper.exe",
    ]) {
        assert!(rc.contains("FILEVERSION 2,0,49,0"), "{}", rc);
        assert!(rc.contains("PRODUCTVERSION 2,0,49,0"), "{}", rc);
        assert!(rc.contains("VALUE \"FileVersion\", \"2.0.49.0\""), "{}", rc);
        assert!(
            rc.contains("VALUE \"ProductVersion\", \"2.0.49.0\""),
            "{}",
            rc
        );
        let policy = rc.replace(filename, "<exe>");
        assert_eq!(
            policy,
            rendered[0].replace("summrise-device.exe", "<exe>"),
            "the version policy must not depend on which executable renders it"
        );
    }
}

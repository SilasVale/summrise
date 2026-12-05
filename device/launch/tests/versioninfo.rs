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

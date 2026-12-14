//! The unkeyed build: both binaries refuse by name before reading an update artifact.

use super::*;

/// The unkeyed half of the key seam: a build without `SUMMRISE_*_PUBKEY` ships the all-zero
/// placeholder, and both binaries must refuse by *name* before they read anything an update could
/// have named. The CI Windows job's last step unsets the variables, rebuilds, and runs exactly this
/// test. It is `#[ignore]`d (I8): the keyed workspace run cannot prove it, and a green skip is not
/// proof. It also refuses to run against a keyed build, so the step cannot pass on the wrong binary.
#[test]
#[ignore = "requires the unkeyed rebuild; the CI job runs it by exact name with --ignored"]
fn a_build_without_a_release_key_refuses_updates_by_name() {
    assert!(
        !launcher_key_was_configured(),
        "this test proves the unkeyed boundary, but the build embedded SUMMRISE_LAUNCHER_PUBKEY. \
         The CI job rebuilds without it and runs this test alone (see the unkeyed step)."
    );
    assert!(
        matches!(
            summrise_launch::parse_pubkey(LAUNCHER_PUBKEY_HEX),
            Err(SigError::Placeholder)
        ),
        "an unkeyed launcher must refuse the placeholder key by name"
    );

    let dir = TempDir::new("placeholder");
    let staged = dir.join("summrise-device.new.exe");
    fs::write(&staged, b"an artifact nobody signed").expect("write the staged fixture");
    let sidecar = Sidecar {
        version: UPDATED_VERSION.to_owned(),
        channel: "stable".to_owned(),
        sha256: "0".repeat(64),
        signature: "0".repeat(128),
    };
    let sidecar_path = dir.join("sidecar.json");
    save_sidecar(&sidecar_path, &sidecar).expect("write the sidecar fixture");

    // The operator-only manual entry point still refuses a placeholder build by name (exit 2 is a
    // usage refusal, not a swap failure).
    let output = Command::new(launcher_exe())
        .arg("--apply")
        .arg(&staged)
        .arg(&sidecar_path)
        .arg("--install")
        .arg(dir.join("install"))
        .arg("--data")
        .arg(dir.join("data"))
        .arg("--port")
        .arg("18081")
        .stdin(Stdio::null())
        .output()
        .expect("run the unkeyed launcher");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(2),
        "an unkeyed `--apply` must exit 2 (a usage refusal, not a swap failure); stderr was:\n{stderr}"
    );
    assert!(
        stderr.contains("placeholder release key"),
        "the refusal must say the key is the placeholder, not fail on the sidecar; \
         stderr was:\n{stderr}"
    );
    assert!(
        !dir.join("install").join("summrise-device.exe").exists(),
        "a refused update must not write anything"
    );

    // The app's own compile-time seam, through its hidden staging mode. It must refuse before it
    // reads the missing artifact: the message names the key, not the file. `--install` is present
    // because the staging command line itself must parse; the refusal is the key, not the usage.
    let output = Command::new(device_exe())
        .arg("--stage")
        .arg("missing-artifact.exe")
        .arg("missing-manifest.json")
        .arg("--install")
        .arg(dir.join("install"))
        .stdin(Stdio::null())
        .output()
        .expect("run the unkeyed device");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "an unkeyed `--stage` must fail; stderr was:\n{stderr}"
    );
    assert!(
        stderr.contains("placeholder release key"),
        "the device's refusal must name the placeholder key before reading the artifact; \
         stderr was:\n{stderr}"
    );
}

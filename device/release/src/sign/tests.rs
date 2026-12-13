//! The signer tests: the shared fixtures and the per-family test modules.

use super::*;

mod key;

const TEST_SEED: [u8; 32] = [7u8; 32];

fn key() -> SigningKey {
    SigningKey::from_bytes(&TEST_SEED)
}

fn request<'a>(version: &'a str, min_version: &'a str) -> SignRequest<'a> {
    SignRequest {
        version,
        channel: Channel::Stable,
        artifact_url: "https://example.test/summrise-device.exe",
        min_version,
        issued_at_ms: now_ms(),
        allow_plaintext: false,
    }
}

/// A directory under the system temp root that removes itself, named for this test process.
struct TestDir(std::path::PathBuf);

impl TestDir {
    fn new(tag: &str) -> TestDir {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "summrise-release-test-{}-{}-{tag}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create the test directory");
        TestDir(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Write `bytes` as the artifact and a 0600 key file holding `TEST_SEED`.
fn artifact_and_key() -> (TestDir, std::path::PathBuf, std::path::PathBuf) {
    let dir = TestDir::new("sidecar");
    let artifact = dir.path().join("summrise-device.exe");
    fs::write(&artifact, b"the artifact bytes").expect("write the artifact");
    let key_file = dir.path().join("launcher.seed");
    fs::write(&key_file, hex_encode(&TEST_SEED)).expect("write the seed");
    set_private(&key_file);
    (dir, artifact, key_file)
}

fn set_private(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).expect("0600");
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[test]
fn a_sidecar_signature_verifies_over_the_documented_message() {
    let (_dir, artifact, key_file) = artifact_and_key();
    let out = artifact.with_file_name("summrise-device.sidecar.json");
    let sidecar = sign_sidecar(&key_file, &artifact, "0.1.1", Channel::Canary, &out)
        .expect("sign the sidecar");
    assert_eq!(sidecar.version, "0.1.1");
    assert_eq!(sidecar.channel, Channel::Canary);
    assert_eq!(
        sidecar.sha256,
        sha256_hex(b"the artifact bytes"),
        "the digest is the artifact's"
    );
    let message = format!("0.1.1\ncanary\n{}", sidecar.sha256);
    use ed25519_dalek::Verifier;
    let signature_bytes = hex_decode(&sidecar.signature).expect("the signature is hex");
    let signature = ed25519_dalek::Signature::from_slice(&signature_bytes).expect("64 bytes");
    key()
        .verifying_key()
        .verify(message.as_bytes(), &signature)
        .expect("the signature covers version, channel and digest — the launcher's exact message");
    let bytes = fs::read(&out).expect("read the sidecar");
    let written: ArtifactSidecar = serde_json::from_slice(&bytes).expect("parse");
    assert_eq!(written, sidecar, "the file is the value that was signed");
    // The launcher's own type must accept the file: one shape, two readers.
    let launcher_view: summrise_launch::Sidecar =
        serde_json::from_slice(&bytes).expect("the launcher parses the sidecar");
    assert_eq!(launcher_view.version, "0.1.1");
    assert_eq!(launcher_view.channel, "canary");
    assert_eq!(launcher_view.sha256, sidecar.sha256);
}

#[test]
fn a_changed_digest_breaks_the_sidecar_signature() {
    let (_dir, artifact, key_file) = artifact_and_key();
    let out = artifact.with_file_name("sidecar.json");
    let sidecar = sign_sidecar(&key_file, &artifact, "0.1.1", Channel::Stable, &out).expect("sign");
    let message = format!("0.1.1\nstable\n{}", "0".repeat(64));
    use ed25519_dalek::Verifier;
    let signature =
        ed25519_dalek::Signature::from_slice(&hex_decode(&sidecar.signature).expect("hex"))
            .expect("64 bytes");
    assert!(
        key()
            .verifying_key()
            .verify(message.as_bytes(), &signature)
            .is_err(),
        "a different digest must not verify against the signed message"
    );
}

#[test]
fn a_sidecar_needs_a_plain_version() {
    let (_dir, artifact, key_file) = artifact_and_key();
    let out = artifact.with_file_name("sidecar.json");
    let error = sign_sidecar(&key_file, &artifact, "v0.1.1", Channel::Canary, &out)
        .expect_err("a tag-style version is refused");
    assert!(matches!(error, SignError::Version { .. }), "{error:?}");
}

#[test]
fn a_signed_document_verifies_and_carries_the_artifact_digest() {
    let key = key();
    let artifact = b"the release bytes";

    let document =
        sign_document(&key, artifact, &request("2.0.3", "2.0.0")).expect("signing succeeds");

    assert_eq!(document.sha256, sha256_hex(artifact));
    assert_eq!(
        document.sha256,
        "86c0ea10853cdebc340b41ccd1a151ff282ec570bad37f52fa2321dd34b7479f"
    );
    assert_eq!(
        crate::document::verify(&document, &key.verifying_key()),
        Ok(())
    );
    assert_eq!(document.signature.len(), 128);
    assert_eq!(document.artifact_signature.len(), 128);
    assert_ne!(
        document.signature, document.artifact_signature,
        "the policy and artifact messages are different, so their signatures are too"
    );
}

#[test]
fn every_version_the_stager_cannot_name_is_refused() {
    let key = key();
    let artifact = b"the release bytes";

    for version in ["+1.0.0", "1.0", "v1.0.0", "1.0.0-rc.1"] {
        let result = sign_document(&key, artifact, &request(version, "2.0.0"));
        assert!(
            matches!(
                result,
                Err(SignError::Version {
                    field: VersionField::Release,
                    ref value,
                }) if value == version
            ),
            "{version:?} must be refused, not signed: {result:?}"
        );
    }
}

#[test]
fn a_malformed_version_is_refused_before_signing() {
    let key = key();
    let artifact = b"the release bytes";

    let bad_release = sign_document(&key, artifact, &request("2.0", "2.0.0"));
    assert!(
        matches!(
            bad_release,
            Err(SignError::Version {
                field: VersionField::Release,
                ..
            })
        ),
        "{bad_release:?}"
    );

    let bad_floor = sign_document(&key, artifact, &request("2.0.3", "2.0.0.1"));
    assert!(
        matches!(
            bad_floor,
            Err(SignError::Version {
                field: VersionField::Minimum,
                ..
            })
        ),
        "{bad_floor:?}"
    );
}

#[test]
fn urls_the_device_refuses_are_refused_before_signing() {
    let key = key();

    for url in [
        "",
        "not a url",
        "ftp://example.test/summrise-device.exe",
        "http://example.test/summrise-device.exe",
    ] {
        let mut request = request("2.0.3", "2.0.0");
        request.artifact_url = url;
        assert!(
            matches!(
                sign_document(&key, b"the release bytes", &request),
                Err(SignError::Url(_))
            ),
            "{url:?} must be refused, not signed"
        );
    }

    // The lane's loopback fixture is the one plain-http exception the device allows.
    let mut request = request("2.0.3", "2.0.0");
    request.artifact_url = "http://127.0.0.1:8080/summrise-device.exe";
    assert!(sign_document(&key, b"the release bytes", &request).is_ok());
}

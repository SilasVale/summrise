//! The signing-core tests: documents, versions and URLs.

use super::*;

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

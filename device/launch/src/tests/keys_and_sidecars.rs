use super::*;

#[test]
fn a_valid_hex_key_parses() {
    let key = signing_key();
    let hex = hex_encode(&key.verifying_key().to_bytes());
    assert_eq!(
        parse_pubkey(&hex).expect("the test key is a valid curve point"),
        key.verifying_key()
    );
}

#[test]
fn a_malformed_key_is_a_typed_error() {
    assert_eq!(parse_pubkey("zz"), Err(SigError::BadPubkey));
    assert_eq!(parse_pubkey("0011"), Err(SigError::BadPubkey));
    assert_eq!(parse_pubkey("0"), Err(SigError::BadPubkey));
}

#[test]
fn the_placeholder_key_is_refused_by_name() {
    assert_eq!(
        parse_pubkey(PLACEHOLDER_PUBKEY_HEX),
        Err(SigError::Placeholder),
        "a placeholder build must say so, not report a malformed key"
    );
}

#[test]
fn the_build_time_key_seam_is_what_the_binary_embeds() {
    match option_env!("SUMMRISE_LAUNCHER_PUBKEY") {
        Some(key) => assert_eq!(LAUNCHER_PUBKEY_HEX, key),
        None => {
            assert_eq!(LAUNCHER_PUBKEY_HEX, PLACEHOLDER_PUBKEY_HEX);
            assert_eq!(
                parse_pubkey(LAUNCHER_PUBKEY_HEX),
                Err(SigError::Placeholder)
            );
        }
    }
}

#[test]
fn a_genuine_sidecar_verifies() {
    let sidecar = sidecar_for("2.0.3", b"binary bytes", &signing_key());
    assert_eq!(
        verify_signature(&sidecar, &signing_key().verifying_key()),
        Ok(())
    );
}

#[test]
fn a_tampered_version_does_not_verify() {
    let mut sidecar = sidecar_for("2.0.3", b"binary bytes", &signing_key());
    sidecar.version = "2.0.4".to_string();
    assert_eq!(
        verify_signature(&sidecar, &signing_key().verifying_key()),
        Err(SigError::BadSignature)
    );
}

#[test]
fn a_tampered_channel_does_not_verify() {
    let mut sidecar = sidecar_for("2.0.3", b"binary bytes", &signing_key());
    sidecar.channel = "canary".to_string();
    assert_eq!(
        verify_signature(&sidecar, &signing_key().verifying_key()),
        Err(SigError::BadSignature),
        "the channel is part of the signed message"
    );
}

#[test]
fn a_channel_with_a_newline_is_refused() {
    let mut sidecar = sidecar_for("2.0.3", b"binary bytes", &signing_key());
    sidecar.channel = "stable\nand-more".to_string();
    assert!(matches!(
        verify_signature(&sidecar, &signing_key().verifying_key()),
        Err(SigError::MalformedChannel(_))
    ));
}

#[test]
fn a_tampered_hash_does_not_verify() {
    let mut sidecar = sidecar_for("2.0.3", b"binary bytes", &signing_key());
    let mut sha = sidecar.sha256.clone();
    sha.replace_range(0..1, if sha.starts_with('0') { "1" } else { "0" });
    sidecar.sha256 = sha;
    assert_eq!(
        verify_signature(&sidecar, &signing_key().verifying_key()),
        Err(SigError::BadSignature)
    );
}

#[test]
fn another_key_does_not_verify() {
    let sidecar = sidecar_for("2.0.3", b"binary bytes", &signing_key());
    let other = SigningKey::from_bytes(&OTHER_SEED);
    assert_eq!(
        verify_signature(&sidecar, &other.verifying_key()),
        Err(SigError::BadSignature)
    );
}

#[test]
fn a_malformed_signature_is_named_as_such() {
    let mut sidecar = sidecar_for("2.0.3", b"binary bytes", &signing_key());
    sidecar.signature = "zz".to_string();
    assert!(matches!(
        verify_signature(&sidecar, &signing_key().verifying_key()),
        Err(SigError::MalformedSignature(_))
    ));
}

#[test]
fn a_malformed_hash_is_named_as_such() {
    let mut sidecar = sidecar_for("2.0.3", b"binary bytes", &signing_key());
    sidecar.sha256 = "not-a-digest".to_string();
    assert!(matches!(
        verify_signature(&sidecar, &signing_key().verifying_key()),
        Err(SigError::MalformedSha(_))
    ));
}

#[test]
fn a_version_with_a_newline_is_refused() {
    let mut sidecar = sidecar_for("2.0.3", b"binary bytes", &signing_key());
    sidecar.version = "2.0.3\nand-more".to_string();
    assert!(matches!(
        verify_signature(&sidecar, &signing_key().verifying_key()),
        Err(SigError::MalformedVersion(_))
    ));
}

#[test]
fn sidecar_round_trips_through_json() {
    let tmp = TempDir::new("sidecar");
    let path = tmp.path().join("sidecar.json");
    let sidecar = sidecar_for("2.0.3", b"binary bytes", &signing_key());
    save_sidecar(&path, &sidecar).expect("save");
    assert_eq!(load_sidecar(&path).expect("load"), sidecar);
}

#[test]
fn a_staged_pair_passes_its_signature_and_digest_checks() {
    let tmp = TempDir::new("staged-pair");
    let exe = tmp.path().join("summrise-device.new.exe");
    let sidecar_path = tmp.path().join("summrise-device.new.json");
    fs::write(&exe, b"the new build").unwrap();
    let sidecar = sidecar_for("2.0.4", b"the new build", &signing_key());
    save_sidecar(&sidecar_path, &sidecar).unwrap();
    let pubkey = hex_encode(signing_key().verifying_key().as_bytes());

    let pair = validate_staged_pair(&exe, &sidecar_path, &pubkey).expect("valid pair");
    assert_eq!(pair.sidecar.version, "2.0.4");
    assert_eq!(pair.exe, exe);
}

#[test]
fn a_staged_pair_with_a_bad_digest_is_refused_before_it_is_used() {
    let tmp = TempDir::new("staged-bad-digest");
    let exe = tmp.path().join("summrise-device.new.exe");
    let sidecar_path = tmp.path().join("summrise-device.new.json");
    fs::write(&exe, b"the new build").unwrap();
    let sidecar = sidecar_for("2.0.4", b"different bytes", &signing_key());
    save_sidecar(&sidecar_path, &sidecar).unwrap();
    let pubkey = hex_encode(signing_key().verifying_key().as_bytes());

    let error = validate_staged_pair(&exe, &sidecar_path, &pubkey).unwrap_err();
    assert!(error.contains("does not match"), "{error}");
}

#[test]
fn an_unkeyed_build_refuses_a_staged_pair_by_name() {
    let tmp = TempDir::new("staged-placeholder");
    let exe = tmp.path().join("summrise-device.new.exe");
    let sidecar_path = tmp.path().join("summrise-device.new.json");
    fs::write(&exe, b"the new build").unwrap();
    let sidecar = sidecar_for("2.0.4", b"the new build", &signing_key());
    save_sidecar(&sidecar_path, &sidecar).unwrap();

    let error = validate_staged_pair(&exe, &sidecar_path, PLACEHOLDER_PUBKEY_HEX).unwrap_err();
    assert!(error.contains("placeholder release key"), "{error}");
}

/// C1, the other direction: the launcher key owns the first generation, the release key owns
/// every update. A staged sidecar the app wrote from a release-key-signed manifest therefore
/// cannot be accepted under the launcher key, and a sidecar signed with the launcher key cannot
/// pass the staged check.
#[test]
fn a_staged_sidecar_signed_with_the_launcher_key_does_not_verify_with_the_release_key() {
    let tmp = TempDir::new("staged-launcher-key");
    let exe = tmp.path().join("summrise-device.new.exe");
    let sidecar_path = tmp.path().join("summrise-device.new.json");
    fs::write(&exe, b"the new build").unwrap();
    let launcher_key = SigningKey::from_bytes(&TEST_SEED);
    let release_key = SigningKey::from_bytes(&OTHER_SEED);
    let sidecar = sidecar_for("2.0.4", b"the new build", &launcher_key);
    save_sidecar(&sidecar_path, &sidecar).unwrap();
    let release_hex = hex_encode(release_key.verifying_key().as_bytes());

    let error = validate_staged_pair(&exe, &sidecar_path, &release_hex)
        .expect_err("a launcher-key-signed update must not pass the staged check");
    assert!(
        error.contains("signature does not verify"),
        "the staged check must report a signature, not a digest: {error}"
    );

    // The same pair signed by the release key is the one the staged check accepts: the refusal
    // above is the key, not the artifact.
    save_sidecar(
        &sidecar_path,
        &sidecar_for("2.0.4", b"the new build", &release_key),
    )
    .unwrap();
    assert!(validate_staged_pair(&exe, &sidecar_path, &release_hex).is_ok());
}

/// The release key is its own compile-time seam, so unkeyed builds fail closed on updates even
/// when the launcher key is configured (and the seed baseline still works).
#[test]
fn the_staged_check_uses_the_release_key_seam() {
    match option_env!("SUMMRISE_RELEASE_PUBKEY") {
        Some(key) => assert_eq!(RELEASE_PUBKEY_HEX, key),
        None => {
            assert_eq!(RELEASE_PUBKEY_HEX, PLACEHOLDER_PUBKEY_HEX);
            let tmp = TempDir::new("staged-release-seam");
            let exe = tmp.path().join("summrise-device.new.exe");
            let sidecar_path = tmp.path().join("summrise-device.new.json");
            fs::write(&exe, b"the new build").unwrap();
            let sidecar = sidecar_for("2.0.4", b"the new build", &signing_key());
            save_sidecar(&sidecar_path, &sidecar).unwrap();

            let error = validate_staged_update(&exe, &sidecar_path).unwrap_err();
            assert!(
                error.contains("placeholder release key"),
                "an unkeyed launcher must refuse updates by name: {error}"
            );
        }
    }
}

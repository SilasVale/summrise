//! The key-material tests: seeds, key files and the digest.

use super::*;

#[test]
fn a_bad_seed_is_refused() {
    for text in ["", "not-hex", "0", "zz", &"7".repeat(62), &"7".repeat(66)] {
        assert!(
            matches!(seed_from_hex(text), Err(SignError::Seed)),
            "{text:?} must not be a seed"
        );
    }
    assert!(seed_from_hex(&"7".repeat(64)).is_ok());
}

#[test]
fn the_artifact_digest_is_the_known_lowercase_hex() {
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let digest = sha256_hex(b"the release bytes");
    assert!(
        digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
        "the digest is lowercase hex: {digest}"
    );
}

#[test]
fn a_generated_seed_is_a_new_key_every_time_and_the_file_is_private() {
    let dir = TestDir::new("keygen");
    let first = dir.path().join("grant.seed");
    let first_pub = generate_seed(&first).expect("generate");
    let second = dir.path().join("grant2.seed");
    let second_pub = generate_seed(&second).expect("generate again");
    assert_ne!(first_pub, second_pub, "two generations are two keys");
    let text = fs::read_to_string(&first).expect("read the seed");
    assert_eq!(text.len(), 64, "the file holds 64 hex characters");
    assert!(text.chars().all(|c| c.is_ascii_hexdigit()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&first).expect("metadata").permissions().mode() & 0o777;
        assert_eq!(
            mode, 0o600,
            "a seed file is private from the moment it exists"
        );
    }
    // The printed public half is the one the seed actually carries.
    let key = read_seed(&first).expect("read it back");
    assert_eq!(first_pub, hex_encode(key.verifying_key().as_bytes()));
}

#[test]
fn a_generated_seed_never_overwrites_an_existing_file() {
    let dir = TestDir::new("keygen-existing");
    let path = dir.path().join("grant.seed");
    fs::write(&path, "existing").expect("write");
    let error = generate_seed(&path).expect_err("an existing seed is not replaced");
    assert!(matches!(error, SignError::KeyFile { .. }), "{error:?}");
    assert_eq!(fs::read_to_string(&path).unwrap(), "existing");
}

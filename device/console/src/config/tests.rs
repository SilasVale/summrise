use super::*;
use std::ffi::OsString;
use std::net::{IpAddr, Ipv4Addr};

fn args(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}

#[test]
fn the_mesh_broker_is_optional_and_validated_at_startup() {
    let base = [
        OPERATOR_TOKEN_FLAG,
        "op.token",
        GRANT_KEY_FLAG,
        "grant.key",
        DATA_FLAG,
        "data",
    ];
    let mut with_mesh = base.to_vec();
    with_mesh.extend([MESH_BROKER_FLAG, "http://127.0.0.1:8080/"]);
    let config = Config::parse(args(&with_mesh)).expect("an http origin is accepted");
    assert_eq!(
        config.mesh_broker.as_deref(),
        Some("http://127.0.0.1:8080"),
        "the URL is validated and canonicalised once, at startup"
    );
    assert!(
        config.mesh_broker_trust.pins().is_empty(),
        "a plaintext loopback broker needs no pin"
    );

    let mut bad = base.to_vec();
    bad.extend([MESH_BROKER_FLAG, "https://broker.example"]);
    assert!(
        matches!(
            Config::parse(args(&bad)),
            Err(ConfigError::Invalid {
                option: MESH_BROKER_FLAG,
                ..
            })
        ),
        "an https broker without a pin must fail at startup"
    );

    let pin = summrise_mesh::Identity::generate().public_hex();
    let mut tls = base.to_vec();
    tls.extend([
        MESH_BROKER_FLAG,
        "https://broker.example:8443",
        MESH_BROKER_PIN_FLAG,
        pin.as_str(),
    ]);
    let config = Config::parse(args(&tls)).expect("https with a pin is accepted");
    assert_eq!(
        config.mesh_broker.as_deref(),
        Some("https://broker.example:8443"),
        "the canonical URL keeps the scheme the operator wrote"
    );
    assert_eq!(config.mesh_broker_trust.pins().len(), 1);

    let mut pin_with_http = base.to_vec();
    pin_with_http.extend([
        MESH_BROKER_FLAG,
        "http://127.0.0.1:8080",
        MESH_BROKER_PIN_FLAG,
        pin.as_str(),
    ]);
    assert!(
        matches!(
            Config::parse(args(&pin_with_http)),
            Err(ConfigError::Invalid {
                option: MESH_BROKER_FLAG,
                ..
            })
        ),
        "a pin with a plaintext broker could never be used"
    );

    let mut public_http = base.to_vec();
    public_http.extend([MESH_BROKER_FLAG, "http://203.0.113.9:8080"]);
    assert!(
        matches!(
            Config::parse(args(&public_http)),
            Err(ConfigError::Invalid {
                option: MESH_BROKER_FLAG,
                ..
            })
        ),
        "plaintext to a public address is refused by default"
    );

    let mut public_http_allowed = base.to_vec();
    public_http_allowed.extend([
        MESH_BROKER_FLAG,
        "http://203.0.113.9:8080",
        MESH_BROKER_ALLOW_INSECURE_FLAG,
    ]);
    let config = Config::parse(args(&public_http_allowed)).expect("the explicit opt-in allows it");
    assert_eq!(
        config.mesh_broker.as_deref(),
        Some("http://203.0.113.9:8080")
    );

    let mut public = base.to_vec();
    public.extend([MESH_BROKER_FLAG, "http://8.8.8.8:8080"]);
    assert!(
        matches!(
            Config::parse(args(&public)),
            Err(ConfigError::Invalid {
                option: MESH_BROKER_FLAG,
                ..
            })
        ),
        "a plaintext broker outside the local boundary must fail at startup"
    );

    let pin = "ab".repeat(32);
    let pinned = format!("https://127.0.0.1:8443#pin={pin}");
    let mut with_pin = base.to_vec();
    with_pin.extend([MESH_BROKER_FLAG, pinned.as_str()]);
    let config = Config::parse(args(&with_pin)).expect("a pinned https broker is accepted");
    assert_eq!(
        config.mesh_broker.as_deref(),
        Some("https://127.0.0.1:8443"),
        "the origin is what the readiness lookup speaks; the pin is C2-2's"
    );
}

#[test]
fn a_missing_flag_is_named() {
    let error = Config::parse(args(&[GRANT_KEY_FLAG, "grant.key", DATA_FLAG, "data"]))
        .expect_err("the operator token flag is required");

    assert_eq!(error, ConfigError::Missing(OPERATOR_TOKEN_FLAG));
    assert!(error.to_string().contains(OPERATOR_TOKEN_FLAG));
}

#[test]
fn the_listener_defaults_to_loopback_and_binds_what_the_flag_names() {
    let config = Config::parse(args(&[
        OPERATOR_TOKEN_FLAG,
        "op.token",
        GRANT_KEY_FLAG,
        "grant.key",
        DATA_FLAG,
        "data",
    ]))
    .expect("the three required flags are enough");

    assert_eq!(config.bind, DEFAULT_BIND);
    assert_eq!(DEFAULT_BIND, IpAddr::V4(Ipv4Addr::LOCALHOST));

    let exposed = Config::parse(args(&[
        OPERATOR_TOKEN_FLAG,
        "op.token",
        GRANT_KEY_FLAG,
        "grant.key",
        DATA_FLAG,
        "data",
        BIND_FLAG,
        "0.0.0.0",
    ]))
    .expect("an explicit bind address is accepted");

    assert_eq!(exposed.bind, IpAddr::V4(Ipv4Addr::UNSPECIFIED));
}

#[test]
fn a_bad_bind_address_is_an_error_not_a_default() {
    let error = Config::parse(args(&[
        OPERATOR_TOKEN_FLAG,
        "op.token",
        GRANT_KEY_FLAG,
        "grant.key",
        DATA_FLAG,
        "data",
        BIND_FLAG,
        "not-an-address",
    ]))
    .expect_err("a bind address must parse");

    assert!(matches!(error, ConfigError::Invalid { option, .. } if option == BIND_FLAG));
}

#[test]
fn a_bad_port_is_an_error_not_a_default() {
    let error = Config::parse(args(&[
        OPERATOR_TOKEN_FLAG,
        "op.token",
        GRANT_KEY_FLAG,
        "grant.key",
        DATA_FLAG,
        "data",
        PORT_FLAG,
        "18080x",
    ]))
    .expect_err("a port must parse");

    assert!(matches!(error, ConfigError::Invalid { option, .. } if option == PORT_FLAG));
}

#[test]
fn the_subkey_flags_are_one_deployment_fact() {
    let base = [
        OPERATOR_TOKEN_FLAG,
        "op.token",
        GRANT_KEY_FLAG,
        "grant.key",
        DATA_FLAG,
        "data",
    ];
    assert_eq!(
        Config::parse(args(&base)).expect("the root path").subkey,
        None
    );

    let mut both = base.to_vec();
    both.extend([
        SUBKEY_KEY_FLAG,
        "sub.key",
        SUBKEY_CERTIFICATE_FLAG,
        "sub.json",
    ]);
    let config = Config::parse(args(&both)).expect("a subkey");
    assert_eq!(
        config.subkey,
        Some(SubkeyConfig {
            key_file: PathBuf::from("sub.key"),
            certificate_file: PathBuf::from("sub.json"),
            min_epoch: 0,
        })
    );

    let mut with_floor = both.clone();
    with_floor.extend([SUBKEY_MIN_EPOCH_FLAG, "7"]);
    assert_eq!(
        Config::parse(args(&with_floor))
            .expect("a floor")
            .subkey
            .expect("the subkey")
            .min_epoch,
        7
    );

    let mut key_only = base.to_vec();
    key_only.extend([SUBKEY_KEY_FLAG, "sub.key"]);
    assert_eq!(
        Config::parse(args(&key_only)).expect_err("no certificate"),
        ConfigError::Missing(SUBKEY_CERTIFICATE_FLAG)
    );

    let mut cert_only = base.to_vec();
    cert_only.extend([SUBKEY_CERTIFICATE_FLAG, "sub.json"]);
    assert_eq!(
        Config::parse(args(&cert_only)).expect_err("no key"),
        ConfigError::Missing(SUBKEY_KEY_FLAG)
    );

    let mut floor_only = base.to_vec();
    floor_only.extend([SUBKEY_MIN_EPOCH_FLAG, "7"]);
    assert!(matches!(
        Config::parse(args(&floor_only)),
        Err(ConfigError::Invalid {
            option: SUBKEY_MIN_EPOCH_FLAG,
            ..
        })
    ));

    let mut bad_floor = both.clone();
    bad_floor.extend([SUBKEY_MIN_EPOCH_FLAG, "seven"]);
    assert!(matches!(
        Config::parse(args(&bad_floor)),
        Err(ConfigError::Invalid {
            option: SUBKEY_MIN_EPOCH_FLAG,
            ..
        })
    ));
}

#[cfg(unix)]
#[test]
fn the_subkey_is_read_verified_and_refused_when_broken() {
    use std::os::unix::fs::PermissionsExt;

    use ed25519_dalek::SigningKey;

    const NOW: u64 = 1_700_000_000_000;
    let dir = std::env::temp_dir().join(format!(
        "summrise-subkey-config-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let root = SigningKey::from_bytes(&[0x51; 32]);
    let subkey_key = SigningKey::from_bytes(&[0x52; 32]);
    let certificate = summrise_protocol::sign_subkey(&root, 1, &subkey_key.verifying_key(), NOW);
    let key_path = dir.join("sub.key");
    let cert_path = dir.join("sub.json");
    std::fs::write(&key_path, "52".repeat(32)).unwrap();
    std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::write(
        &cert_path,
        serde_json::to_vec(&certificate).expect("a certificate"),
    )
    .unwrap();
    let subkey = SubkeyConfig {
        key_file: key_path.clone(),
        certificate_file: cert_path.clone(),
        min_epoch: 0,
    };

    // No subkey is the root path: no chain to check, nothing loaded.
    assert!(load_subkey(None, &root.verifying_key(), 1, NOW)
        .expect("the root path")
        .is_none());
    // A good chain loads the key it names.
    let loaded = load_subkey(Some(&subkey), &root.verifying_key(), 1, NOW)
        .expect("the chain verifies")
        .expect("a subkey");
    assert_eq!(loaded.certificate, certificate);
    assert_eq!(loaded.key.verifying_key(), subkey_key.verifying_key());
    assert_eq!(loaded.min_epoch, 0);

    // The floor is the deployment's: an older epoch refuses startup.
    let mut raised = subkey.clone();
    raised.min_epoch = 2;
    assert!(matches!(
        load_subkey(Some(&raised), &root.verifying_key(), 1, NOW),
        Err(StartupError::BadSecret {
            flag: SUBKEY_CERTIFICATE_FLAG,
            ..
        })
    ));
    // A workspace epoch the certificate does not name refuses too.
    assert!(matches!(
        load_subkey(Some(&subkey), &root.verifying_key(), 2, NOW),
        Err(StartupError::BadSecret {
            flag: SUBKEY_CERTIFICATE_FLAG,
            ..
        })
    ));
    // An expired certificate refuses.
    assert!(matches!(
        load_subkey(
            Some(&subkey),
            &root.verifying_key(),
            1,
            NOW + summrise_protocol::MAX_SUBKEY_CERT_AGE_MS + 1
        ),
        Err(StartupError::BadSecret {
            flag: SUBKEY_CERTIFICATE_FLAG,
            ..
        })
    ));
    // Another root refuses: the certificate does not chain to it.
    let other_root = SigningKey::from_bytes(&[0x53; 32]);
    assert!(matches!(
        load_subkey(Some(&subkey), &other_root.verifying_key(), 1, NOW),
        Err(StartupError::BadSecret {
            flag: SUBKEY_CERTIFICATE_FLAG,
            ..
        })
    ));
    // A key that is not the certificate's refuses, naming the key file.
    std::fs::write(&key_path, "54".repeat(32)).unwrap();
    assert!(matches!(
        load_subkey(Some(&subkey), &root.verifying_key(), 1, NOW),
        Err(StartupError::BadSecret {
            flag: SUBKEY_KEY_FLAG,
            ..
        })
    ));
    std::fs::write(&key_path, "52".repeat(32)).unwrap();
    // A second reader of the signing seed is refused before it is used.
    std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(matches!(
        load_subkey(Some(&subkey), &root.verifying_key(), 1, NOW),
        Err(StartupError::InsecurePermissions {
            name: SUBKEY_KEY_FLAG,
            ..
        })
    ));
    std::fs::remove_dir_all(&dir).ok();
}

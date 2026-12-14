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
fn ops_frame_upstream_and_credential_are_configured_together_and_validated() {
    let base = [
        OPERATOR_TOKEN_FLAG,
        "op.token",
        GRANT_KEY_FLAG,
        "grant.key",
        DATA_FLAG,
        "data",
    ];
    let device_id = "ab".repeat(32);
    let upstream = "ws://127.0.0.1:7738/ops/frames";

    // The preferred form: a device id, signed per attempt. The token file is the break-glass.
    let mut configured = base.to_vec();
    configured.extend([
        OPS_FRAME_UPSTREAM_FLAG,
        upstream,
        OPS_FRAME_DEVICE_FLAG,
        device_id.as_str(),
    ]);
    let config = Config::parse(args(&configured)).expect("a ws origin and a device id");
    assert_eq!(config.ops_frame_upstream.as_deref(), Some(upstream));
    assert_eq!(config.ops_frame_device.as_deref(), Some(device_id.as_str()));
    assert_eq!(config.ops_device_token_file, None);

    let mut token = base.to_vec();
    token.extend([
        OPS_FRAME_UPSTREAM_FLAG,
        upstream,
        OPS_DEVICE_TOKEN_FLAG,
        "device.token",
    ]);
    let config = Config::parse(args(&token)).expect("the legacy token file is still accepted");
    assert_eq!(
        config.ops_device_token_file,
        Some(PathBuf::from("device.token"))
    );
    assert_eq!(config.ops_frame_device, None);

    // Anything the relay cannot dial as a WebSocket is refused at startup.
    for bad in [
        "http://127.0.0.1:7738/ops/frames",
        "ws://",
        "ws:///ops/frames",
        "ws://user:pass@127.0.0.1:7738/ops/frames",
        "not a url",
    ] {
        let mut arguments = base.to_vec();
        arguments.extend([OPS_FRAME_UPSTREAM_FLAG, bad, OPS_DEVICE_TOKEN_FLAG, "t"]);
        assert!(
            matches!(
                Config::parse(args(&arguments)),
                Err(ConfigError::Invalid {
                    option: OPS_FRAME_UPSTREAM_FLAG,
                    ..
                })
            ),
            "upstream={bad}"
        );
    }

    // A device id is 64 lowercase hex: a typo is a startup error, not a later 403.
    for bad in [
        "".to_owned(),
        "ab".repeat(31),
        "AB".repeat(32),
        "zz".repeat(32),
        format!("{}g", "ab".repeat(31)),
    ] {
        let mut arguments = base.to_vec();
        arguments.extend([
            OPS_FRAME_UPSTREAM_FLAG,
            upstream,
            OPS_FRAME_DEVICE_FLAG,
            bad.as_str(),
        ]);
        assert!(
            matches!(
                Config::parse(args(&arguments)),
                Err(ConfigError::Invalid {
                    option: OPS_FRAME_DEVICE_FLAG,
                    ..
                })
            ),
            "device id={bad:?}"
        );
    }

    // Two credentials at once is ambiguous: one path is always chosen explicitly.
    let mut both = base.to_vec();
    both.extend([
        OPS_FRAME_UPSTREAM_FLAG,
        upstream,
        OPS_FRAME_DEVICE_FLAG,
        device_id.as_str(),
        OPS_DEVICE_TOKEN_FLAG,
        "device.token",
    ]);
    assert!(
        matches!(
            Config::parse(args(&both)),
            Err(ConfigError::Invalid {
                option: OPS_FRAME_DEVICE_FLAG,
                ..
            })
        ),
        "both credentials must be refused"
    );

    // Half a configuration is a named error, never a silent no-op.
    let mut upstream_only = base.to_vec();
    upstream_only.extend([OPS_FRAME_UPSTREAM_FLAG, upstream]);
    assert!(
        matches!(
            Config::parse(args(&upstream_only)),
            Err(ConfigError::Invalid {
                option: OPS_FRAME_UPSTREAM_FLAG,
                ..
            })
        ),
        "an upstream with no credential names the two alternatives"
    );
    let mut token_only = base.to_vec();
    token_only.extend([OPS_DEVICE_TOKEN_FLAG, "device.token"]);
    assert_eq!(
        Config::parse(args(&token_only)).expect_err("no upstream"),
        ConfigError::Missing(OPS_FRAME_UPSTREAM_FLAG)
    );
    let mut device_only = base.to_vec();
    device_only.extend([OPS_FRAME_DEVICE_FLAG, device_id.as_str()]);
    assert_eq!(
        Config::parse(args(&device_only)).expect_err("no upstream"),
        ConfigError::Missing(OPS_FRAME_UPSTREAM_FLAG)
    );
}

#[test]
fn ops_device_token_file_is_private_and_non_empty() {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    let dir = std::env::temp_dir().join(format!(
        "summrise-frame-token-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("device.token");

    std::fs::write(&path, "server-token\n").unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        load_ops_device_token(&path).expect("a private token"),
        "server-token"
    );

    #[cfg(unix)]
    {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            load_ops_device_token(&path),
            Err(StartupError::InsecurePermissions {
                name: OPS_DEVICE_TOKEN_FLAG,
                ..
            })
        ));

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    std::fs::write(&path, " \n").unwrap();
    assert!(matches!(
        load_ops_device_token(&path),
        Err(StartupError::BadSecret {
            flag: OPS_DEVICE_TOKEN_FLAG,
            ..
        })
    ));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn the_port_defaults_and_every_other_flag_is_required() {
    let config = Config::parse(args(&[
        OPERATOR_TOKEN_FLAG,
        "op.token",
        GRANT_KEY_FLAG,
        "grant.key",
        DATA_FLAG,
        "data",
    ]))
    .expect("the three required flags are enough");

    assert_eq!(config.operator_token_file, PathBuf::from("op.token"));
    assert_eq!(config.grant_key_file, PathBuf::from("grant.key"));
    assert_eq!(config.data, PathBuf::from("data"));
    assert_eq!(config.bind, DEFAULT_BIND);
    assert_eq!(config.port, DEFAULT_PORT);
}

#[test]
fn the_ops_policy_defaults_to_view_and_refuses_takeover_until_named() {
    let base = [
        OPERATOR_TOKEN_FLAG,
        "op.token",
        GRANT_KEY_FLAG,
        "grant.key",
        DATA_FLAG,
        "data",
    ];
    let config = Config::parse(args(&base)).expect("the three required flags are enough");
    assert_eq!(config.ops_policy, OpsPolicy::default());
    assert!(
        config.ops_policy.view,
        "the operator's view is on by default"
    );
    assert!(!config.ops_policy.takeover, "takeover is never a default");

    let mut takeover = base.to_vec();
    takeover.extend([OPS_TAKEOVER_FLAG, "on"]);
    let config = Config::parse(args(&takeover)).expect("an explicit switch parses");
    assert!(config.ops_policy.takeover);

    let mut bad = base.to_vec();
    bad.extend([OPS_VIEW_FLAG, "maybe"]);
    assert!(matches!(
        Config::parse(args(&bad)),
        Err(ConfigError::Invalid {
            option: OPS_VIEW_FLAG,
            ..
        })
    ));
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
fn the_trusted_proxy_is_optional_and_must_name_one_address() {
    let base = [
        OPERATOR_TOKEN_FLAG,
        "op.token",
        GRANT_KEY_FLAG,
        "grant.key",
        DATA_FLAG,
        "data",
    ];

    let plain = Config::parse(args(&base)).expect("the three required flags are enough");
    assert_eq!(
        plain.trusted_proxy, None,
        "without the flag no header is believed"
    );

    let mut trusted = base.to_vec();
    trusted.extend([TRUSTED_PROXY_FLAG, "100.85.163.159"]);
    let config = Config::parse(args(&trusted)).expect("one proxy address is accepted");
    assert_eq!(
        config.trusted_proxy,
        Some(IpAddr::V4(Ipv4Addr::new(100, 85, 163, 159))),
        "the address is what the peer comparison will use"
    );

    for wildcard in ["0.0.0.0", "::"] {
        let mut bad = base.to_vec();
        bad.extend([TRUSTED_PROXY_FLAG, wildcard]);
        assert!(
            matches!(
                Config::parse(args(&bad)),
                Err(ConfigError::Invalid { option, .. }) if option == TRUSTED_PROXY_FLAG
            ),
            "a wildcard would mean believing every peer that can connect"
        );
    }

    let mut bad = base.to_vec();
    bad.extend([TRUSTED_PROXY_FLAG, "not-an-address"]);
    assert!(matches!(
        Config::parse(args(&bad)),
        Err(ConfigError::Invalid { option, .. }) if option == TRUSTED_PROXY_FLAG
    ));
}

/// N4: the panel door's argument is a device id, spelled bare or as `panel://<id>`.
/// The authority is id-shaped only; a bare id keeps its old meaning byte for byte.
#[test]
fn a_panel_uri_names_the_frame_device_and_a_bare_id_is_unchanged() {
    let id = "ab".repeat(32);
    let panel = format!("panel://{id}");
    assert_eq!(panel_device(&panel), Ok(id.as_str()));
    assert_eq!(panel_device(&id), Ok(id.as_str()));
}

/// The wrong-door sentence is the ADR's bounded one, not a lookup or a guess.
#[test]
fn an_mcp_uri_at_the_panel_door_is_a_typed_wrong_door_refusal() {
    let error = panel_device("mcp://terminal").expect_err("the MCP scheme serves another door");
    assert_eq!(error.code(), "wrong_door");
    assert_eq!(
        error.detail(),
        "mcp:// addresses an MCP service; pass panel:// or a device id"
    );
}

/// Every malformed attempt is typed, bounded, and never repeats a device or workspace name.
#[test]
fn malformed_panel_addresses_are_typed_refusals() {
    let id = "ab".repeat(32);
    for value in [
        "panel://",
        "panel://terminal",
        format!("panel://{id}/view").as_str(),
        format!("panel://{}", "a".repeat(65)).as_str(),
        format!("panel://{}", "AB".repeat(32)).as_str(),
        "http://x",
    ] {
        let error = panel_device(value).expect_err("{value} is not a panel address");
        assert_eq!(error.code(), "invalid_service_uri", "{value}");
        let authority = value
            .split_once("://")
            .map(|(_, tail)| tail)
            .unwrap_or(value);
        if !authority.is_empty() {
            assert!(!error.detail().contains(authority), "no echo: {value}");
        }
    }
}

#[test]
fn the_frame_device_flag_accepts_a_panel_uri_and_refuses_the_wrong_door() {
    let base = [
        OPERATOR_TOKEN_FLAG,
        "op.token",
        GRANT_KEY_FLAG,
        "grant.key",
        DATA_FLAG,
        "data",
        OPS_FRAME_UPSTREAM_FLAG,
        "ws://127.0.0.1:7738/ops/frames",
    ];
    let id = "ab".repeat(32);
    let panel = format!("panel://{id}");
    let mut uri = base.to_vec();
    uri.extend([OPS_FRAME_DEVICE_FLAG, panel.as_str()]);
    let config = Config::parse(args(&uri)).expect("the panel spelling configures the relay");
    assert_eq!(config.ops_frame_device.as_deref(), Some(panel.as_str()));

    let mut wrong = base.to_vec();
    wrong.extend([OPS_FRAME_DEVICE_FLAG, "mcp://terminal"]);
    assert!(matches!(
        Config::parse(args(&wrong)),
        Err(ConfigError::Invalid { option, .. }) if option == OPS_FRAME_DEVICE_FLAG
    ));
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

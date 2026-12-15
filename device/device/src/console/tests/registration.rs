//! Console tests: the endpoint: registration file, channel URL, credential pin and console key.

use super::*;

#[test]
fn the_pinned_key_refuses_the_placeholder_and_a_malformed_key() {
    assert_eq!(
        parse_console_key(Some(PLACEHOLDER_CONSOLE_GRANT_KEY_HEX)),
        Err(KeyError::Placeholder)
    );
    assert_eq!(parse_console_key(None), Err(KeyError::Placeholder));
    assert_eq!(parse_console_key(Some("not-hex")), Err(KeyError::BadKey));
    assert!(
        parse_console_key(Some(&hex(&signing().verifying_key().to_bytes()))).is_ok(),
        "a real key is accepted"
    );
}

/// A refusal is final; a network fault is not. The classifier is the difference between a device
/// that re-enrolls and one that retries a dead token for ever.
#[test]
fn an_authentication_refusal_is_told_apart_from_a_network_fault() {
    for status in [401u16, 403] {
        let response = tokio_tungstenite::tungstenite::http::Response::builder()
            .status(status)
            .body(None)
            .expect("a response builds");
        let error = tokio_tungstenite::tungstenite::Error::Http(Box::new(response));
        assert_eq!(refusal_status(&error), Some(status));
    }

    let response = tokio_tungstenite::tungstenite::http::Response::builder()
        .status(502)
        .body(None)
        .expect("a response builds");
    let error = tokio_tungstenite::tungstenite::Error::Http(Box::new(response));
    assert_eq!(
        refusal_status(&error),
        None,
        "a gateway fault is worth retrying"
    );
    assert_eq!(
        refusal_status(&tokio_tungstenite::tungstenite::Error::ConnectionClosed),
        None
    );
}

#[test]
fn the_channel_url_accepts_the_console_spellings_and_refuses_the_rest() {
    for (base, expected) in [
        (
            "ws://127.0.0.1:8080",
            "ws://127.0.0.1:8080/devices/ab/channel?v=0.0.0-test",
        ),
        (
            "http://127.0.0.1:8080/",
            "ws://127.0.0.1:8080/devices/ab/channel?v=0.0.0-test",
        ),
        (
            "https://console.example.test",
            "wss://console.example.test/devices/ab/channel?v=0.0.0-test",
        ),
        (
            "wss://console.example.test/console",
            "wss://console.example.test/console/devices/ab/channel?v=0.0.0-test",
        ),
    ] {
        let actual = channel_url(base, "ab", "0.0.0-test", None, true).expect(base);
        assert!(actual.starts_with(expected), "{base}: {actual}");
        // The machine's own name follows the version, encoded so a space or `&` survives.
        if let Some(name) = host_name() {
            assert_eq!(
                actual,
                format!("{expected}&n={}", percent_encode(&name)),
                "{base}: the name is announced with the version"
            );
        }
    }

    for bad in [
        "",
        "console.example.test",
        "ftp://host",
        "ws://",
        "ws://host/a b",
    ] {
        assert!(
            channel_url(bad, "ab", "0.0.0-test", None, true).is_err(),
            "{bad:?} must be refused"
        );
    }
}

/// Plaintext to another machine carries the registration token in the clear; to this machine it
/// never crosses a wire. The operator's `allow_plaintext` is the only way past the rule.
#[test]
fn a_plaintext_channel_is_loopback_or_explicitly_allowed() {
    for base in [
        "ws://127.0.0.1:19000",
        "http://127.0.0.1:19000/console",
        "ws://localhost:19000",
        "ws://[::1]:19000",
        // A tailnet / LAN link is private transport, so it needs no allowance: the deployed
        // device reaches its console this way (100.74.250.98), and refusing it rolled a working
        // install back once.
        "ws://100.74.250.98:19000",
        "ws://10.1.2.3:19000",
        "ws://192.168.1.5:19000",
        "ws://[fd7a:115c:a1e0::1]:19000",
        "https://console.example.test",
        "wss://console.example.test",
    ] {
        assert!(
            channel_url(base, "ab", "0.0.0-test", None, false).is_ok(),
            "{base:?} must be accepted without an allowance"
        );
    }

    for base in [
        "ws://8.8.8.8:19000",
        "http://console.example.test",
        "ws://203.0.113.10:19000",
    ] {
        let error = channel_url(base, "ab", "0.0.0-test", None, false)
            .expect_err("plaintext off this machine is refused by default");
        assert!(
            matches!(error, ConsoleError::PlaintextChannel { .. }),
            "{base}: {error:?}"
        );
        let allowed = channel_url(base, "ab", "0.0.0-test", None, true)
            .expect("an explicit allowance is honoured");
        assert!(
            allowed.starts_with("ws://"),
            "{base}: an allowed plaintext base still becomes a ws channel: {allowed}"
        );
    }

    let error =
        channel_url("ws://8.8.8.8:19000", "ab", "0.0.0-test", None, false).expect_err("refused");
    assert!(
        error.to_string().contains("8.8.8.8"),
        "the refusal names the host: {error}"
    );
}

#[test]
fn the_enrollment_file_accepts_the_registration_response_and_two_plain_values() {
    let json = format!(r#"{{"id":"{}","token":"{}"}}"#, device_id(), token());
    assert_eq!(
        parse_enrollment(&json),
        Some((device_id(), token())),
        "the console's own registration response is the primary shape"
    );
    for text in [
        format!("{}\n{}\n", device_id(), token()),
        format!("{} {}", device_id(), token()),
        format!("{}{}{}", device_id(), ":", token()),
    ] {
        assert_eq!(parse_enrollment(&text), Some((device_id(), token())));
    }
    for bad in [
        "",
        "abc",
        &"ab".repeat(31),
        &format!("{} {}", device_id(), "zz"),
    ] {
        assert_eq!(parse_enrollment(bad), None, "{bad:?}");
    }
}

#[test]
fn the_endpoint_loads_the_registration_file_and_builds_the_channel_url() {
    // The node identity check below reads a process-wide env var; hold the same lock so this
    // test always observes the unset environment it assumes.
    let _lock = NODE_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = TempDir::new("console-enrollment");
    let token_file = dir.join("console.json");
    fs::write(
        &token_file,
        serde_json::json!({
            "id": device_id(),
            "public_key": device_id(),
            "name": "the test device",
            "registered_at_ms": 1,
            "last_seen_ms": 1,
            "token": token(),
        })
        .to_string(),
    )
    .expect("the registration response is written");
    #[cfg(windows)]
    summrise_winsec::protect_file(&token_file)
        .expect("the fixture token file is protected the way enrollment writes it");
    let mut config = Config {
        install: dir.join("install"),
        data: dir.join("data"),
        port: 0,
        token_file: dir.join("token"),
        files_root: dir.join("workspace"),
        files_shared_root: None,
        release_version: None,
        release_sha: None,
        release_channel: None,
        supervised: false,
        console_url: Some("https://console.example.test".to_owned()),
        console_token_file: Some(token_file),
        console_allow_plaintext: true,
        mesh_broker: None,
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: false,
        entry: crate::entry::EntryConfig::default(),
    };

    let loaded = ConsoleEndpoint::from_config(&config)
        .expect("the registration file loads")
        .expect("both console facts are present");
    assert_eq!(loaded.device_id, device_id());
    assert_eq!(loaded.token, token());
    let mut expected = format!(
        "wss://console.example.test/devices/{}/channel?v={}",
        device_id(),
        env!("CARGO_PKG_VERSION")
    );
    // The machine's name rides with the version wherever the machine has one. An expectation that
    // hardcodes its absence passes on a runner that inherits neither `COMPUTERNAME` nor `HOSTNAME`
    // (the Linux job does not) and fails on every Windows machine, where `COMPUTERNAME` is always
    // set — which is how this test went red on 2026-10-24 (run 40080082612) after 98 commits of
    // nobody running it.
    if let Some(name) = host_name() {
        expected.push_str(&format!("&n={}", percent_encode(&name)));
    }
    assert_eq!(loaded.channel_url, expected);

    config.console_url = None;
    config.console_token_file = None;
    assert!(
        matches!(ConsoleEndpoint::from_config(&config), Ok(None)),
        "no console facts means the feature is off, not an error"
    );
}

// ---- P2-2: the node identity check (SUMMRISE_NODE=1) ----

#[test]
fn node_mode_refuses_a_workspace_credential_that_does_not_match_its_identity() {
    let _env = node_env(Some("1"));
    let key = SigningKey::from_bytes(&[0x57; 32]);
    let (dir, config, node_id) = node_link("p3-2-credential-mismatch", true);
    let node_id = node_id.expect("the fixture minted an identity");
    let other = "cd".repeat(32);
    write_credential_file(
        &dir,
        &node_id,
        signed_credential(&key, &"ab".repeat(16), &other, &other),
    );
    let token_file = config
        .console_token_file
        .clone()
        .expect("the fixture configured a token file");

    let error = ConsoleEndpoint::from_config_with_key(&config, Some(key.verifying_key()))
        .expect_err("a credential for another node is refused");
    assert!(
        matches!(error, ConsoleError::CredentialMismatch { .. }),
        "the refusal is typed: {error}"
    );
    let message = error.to_string();
    assert!(
        message.contains(&other) && message.contains(&node_id),
        "the refusal names both ids: {message}"
    );
    assert!(
        message.contains(&token_file.display().to_string()),
        "the refusal names the file: {message}"
    );
    assert!(
        !message.contains(&token()) && !message.contains("ab".repeat(16).as_str()),
        "the refusal carries neither the token nor the workspace: {message}"
    );
    assert!(
        !config.data.join("events.jsonl").exists(),
        "a startup refusal writes no audit row"
    );
}

#[test]
fn a_token_file_without_a_credential_loads_as_legacy() {
    // The legacy file stays the primary shape in both flag states: no credential means no pin,
    // and the channel opens exactly as it did before this slice.
    for value in [None, Some("1")] {
        let _env = node_env(value);
        let (_dir, config, node_id) = node_link("p3-2-credential-legacy", true);
        let _ = node_id.expect("the fixture minted an identity");
        let endpoint = ConsoleEndpoint::from_config_with_key(&config, None)
            .expect("a token file with no credential still loads")
            .expect("the console link is configured");
        assert!(
            endpoint.pin().is_none(),
            "a legacy file pins no workspace or epoch"
        );
    }
}

// ---- C5b M1 Step 1: the boot re-verify chain-checks the persisted subkey sibling ----

/// Write the token file enrolment wrote: the credential and, when a subkey signed
/// it, the certificate beside it.
fn write_subkey_credential_file(
    dir: &TempDir,
    channel_id: &str,
    envelope: EnrollmentEnvelope,
    subkey: Option<serde_json::Value>,
) {
    let token_file = dir.join("console-token.json");
    let mut document = serde_json::json!({
        "id": channel_id,
        "token": token(),
        "enrollment": envelope,
    });
    if let Some(subkey) = subkey {
        document["subkey"] = subkey;
    }
    fs::write(&token_file, document.to_string()).expect("the credential file is written");
    #[cfg(windows)]
    summrise_winsec::protect_file(&token_file)
        .expect("the fixture token file is protected the way enrollment writes it");
}

#[test]
fn boot_chain_checks_a_persisted_subkey_credential() {
    let _env = node_env(Some("1"));
    let root = SigningKey::from_bytes(&[0x57; 32]);
    let subkey = SigningKey::from_bytes(&[0x58; 32]);
    let (dir, config, node_id) = node_link("p3-2-credential-subkey-ok", true);
    let node_id = node_id.expect("the fixture minted an identity");
    // `signed_credential` issues at epoch 2: the certificate names the same epoch.
    let envelope = signed_credential(&subkey, &"ab".repeat(16), &node_id, &node_id);
    let certificate =
        summrise_protocol::sign_subkey(&root, 2, &subkey.verifying_key(), 1_700_000_000_000);
    write_subkey_credential_file(&dir, &node_id, envelope, Some(certificate.to_value()));

    let endpoint = ConsoleEndpoint::from_config_with_key(&config, Some(root.verifying_key()))
        .expect("a chained persisted credential loads at boot")
        .expect("the console link is configured");
    assert_eq!(
        endpoint.pin(),
        Some(&WorkspacePin::from_credential(&"ab".repeat(16), 2)),
        "the boot chain-check seeds the same pin enrolment admitted"
    );
}

#[test]
fn boot_still_loads_a_root_signed_credential_without_a_certificate() {
    let _env = node_env(Some("1"));
    let root = SigningKey::from_bytes(&[0x57; 32]);
    let (dir, config, node_id) = node_link("p3-2-credential-root-ok", true);
    let node_id = node_id.expect("the fixture minted an identity");
    let envelope = signed_credential(&root, &"ab".repeat(16), &node_id, &node_id);
    write_subkey_credential_file(&dir, &node_id, envelope, None);

    let endpoint = ConsoleEndpoint::from_config_with_key(&config, Some(root.verifying_key()))
        .expect("the root path is unchanged at boot")
        .expect("the console link is configured");
    assert_eq!(
        endpoint.pin(),
        Some(&WorkspacePin::from_credential(&"ab".repeat(16), 2)),
        "a root-signed credential pins exactly as before"
    );
}

#[test]
fn boot_refuses_a_broken_or_missing_persisted_subkey_chain() {
    let _env = node_env(Some("1"));
    let root = SigningKey::from_bytes(&[0x57; 32]);
    let subkey = SigningKey::from_bytes(&[0x58; 32]);
    let mismatch =
        summrise_protocol::sign_subkey(&root, 3, &subkey.verifying_key(), 1_700_000_000_000)
            .to_value();
    // A subkey-signed credential whose persisted chain is broken — or absent, which
    // would leave only the root to check a subkey signature against — is a typed
    // refusal at boot, never the root fallback.
    for (label, persisted) in [("epoch mismatch", Some(mismatch)), ("no certificate", None)] {
        let (dir, config, node_id) = node_link("p3-2-credential-subkey-broken", true);
        let node_id = node_id.expect("the fixture minted an identity");
        let envelope = signed_credential(&subkey, &"ab".repeat(16), &node_id, &node_id);
        write_subkey_credential_file(&dir, &node_id, envelope, persisted);

        let error = ConsoleEndpoint::from_config_with_key(&config, Some(root.verifying_key()))
            .expect_err("a broken persisted chain is refused at boot");
        assert!(
            matches!(
                error,
                ConsoleError::Credential {
                    reason: summrise_protocol::enrollment::EnrollmentError::BadSignature,
                    ..
                }
            ),
            "{label}: the refusal is typed: {error}"
        );
    }
}

// ---- C5b M5-2a: the stored enrollment credential keeps booting after a floor raise ----

#[test]
fn a_restart_after_a_rotation_with_an_epoch_n_credential_still_boots() {
    let _env = node_env(Some("1"));
    let _floor = crate::node::process_floor_for_test(3);
    assert_eq!(
        crate::node::persisted_floor(),
        3,
        "the guard installed the persisted learned floor at N+1"
    );
    let root = SigningKey::from_bytes(&[0x57; 32]);
    let subkey = SigningKey::from_bytes(&[0x58; 32]);
    let (dir, config, node_id) = node_link("m5-2a-boot-persisted-floor", true);
    let node_id = node_id.expect("the fixture minted an identity");
    // `signed_credential` issues at epoch 2: the stored credential is epoch N, and the learned
    // floor is N+1.
    let envelope = signed_credential(&subkey, &"ab".repeat(16), &node_id, &node_id);
    let certificate =
        summrise_protocol::sign_subkey(&root, 2, &subkey.verifying_key(), 1_700_000_000_000);
    write_subkey_credential_file(&dir, &node_id, envelope, Some(certificate.to_value()));

    let endpoint = ConsoleEndpoint::from_config_with_key(&config, Some(root.verifying_key()))
        .expect("the stored epoch-N credential still boots under a persisted floor of N+1")
        .expect("the console link is configured");
    assert_eq!(
        endpoint.pin(),
        Some(&WorkspacePin::from_credential(&"ab".repeat(16), 2)),
        "the boot pin is the credential's own N, not the raised floor"
    );
}

#[test]
fn an_env_floor_raised_above_the_stored_credential_still_boots() {
    let _env = node_env(Some("1"));
    // The guard sets the deployment floor at N+1 for its window; boot must ignore it for the
    // stored credential.
    let _floor = crate::node::process_floor_with_env_for_test(0, Some("3"));
    let root = SigningKey::from_bytes(&[0x57; 32]);
    let subkey = SigningKey::from_bytes(&[0x58; 32]);
    let (dir, config, node_id) = node_link("m5-2a-boot-env-floor", true);
    let node_id = node_id.expect("the fixture minted an identity");
    let envelope = signed_credential(&subkey, &"ab".repeat(16), &node_id, &node_id);
    let certificate =
        summrise_protocol::sign_subkey(&root, 2, &subkey.verifying_key(), 1_700_000_000_000);
    write_subkey_credential_file(&dir, &node_id, envelope, Some(certificate.to_value()));

    let endpoint = ConsoleEndpoint::from_config_with_key(&config, Some(root.verifying_key()))
        .expect("the stored epoch-N credential still boots under an env floor of N+1")
        .expect("the console link is configured");
    assert_eq!(
        endpoint.pin(),
        Some(&WorkspacePin::from_credential(&"ab".repeat(16), 2)),
        "the boot pin is the credential's own N, not the env floor"
    );
}

#[test]
fn a_genuinely_invalid_credential_still_fails_under_a_raised_floor() {
    let _env = node_env(Some("1"));
    let _floor = crate::node::process_floor_for_test(3);
    let root = SigningKey::from_bytes(&[0x57; 32]);
    let forged = SigningKey::from_bytes(&[0x59; 32]);
    let (dir, config, node_id) = node_link("m5-2a-boot-invalid-under-floor", true);
    let node_id = node_id.expect("the fixture minted an identity");
    let envelope = signed_credential(&forged, &"ab".repeat(16), &node_id, &node_id);
    write_subkey_credential_file(&dir, &node_id, envelope, None);

    let error = ConsoleEndpoint::from_config_with_key(&config, Some(root.verifying_key()))
        .expect_err("a credential signed by another key still fails under the raised floor");
    assert!(
        matches!(
            error,
            ConsoleError::Credential {
                reason: summrise_protocol::enrollment::EnrollmentError::BadSignature,
                ..
            }
        ),
        "the historical baseline does not make a forged credential verify: {error}"
    );
}

// The process-wide pin is shared with the assertion tests in `remote`, so both modules take
// the one lock `node` declares rather than each keeping its own.

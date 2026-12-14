use super::*;

#[test]
fn port_defaults_to_7737() {
    let config = parse_config(&[], Path::new("/opt/Summrise"), None).unwrap();
    assert_eq!(config.port, DEFAULT_PORT);
    assert_eq!(config.data, Path::new("/opt/Summrise/data"));
}

#[test]
fn port_comes_from_the_environment_when_no_flag_is_given() {
    let config = parse_config(&[], Path::new("/opt/Summrise"), Some("19000")).unwrap();
    assert_eq!(config.port, 19000);
}

#[test]
fn the_port_flag_beats_the_environment() {
    let args = vec!["--port".to_string(), "19001".to_string()];
    let config = parse_config(&args, Path::new("/opt/Summrise"), Some("19000")).unwrap();
    assert_eq!(config.port, 19001);
}

#[test]
fn install_and_data_flags_are_read() {
    let args = vec![
        "--install".to_string(),
        "/srv/Summrise".to_string(),
        "--data".to_string(),
        "/var/lib/summrise".to_string(),
    ];
    let config = parse_config(&args, Path::new("/opt/Summrise"), None).unwrap();
    assert_eq!(config.install, Path::new("/srv/Summrise"));
    assert_eq!(config.data, Path::new("/var/lib/summrise"));
}

#[test]
fn an_invalid_port_is_an_error() {
    let args = vec!["--port".to_string(), "not-a-port".to_string()];
    assert!(parse_config(&args, Path::new("/opt/Summrise"), None).is_err());
    let args = vec!["--port".to_string(), "0".to_string()];
    assert!(parse_config(&args, Path::new("/opt/Summrise"), None).is_err());
}

#[test]
fn the_service_name_defaults_to_the_installers_name() {
    let args = vec![
        "--install".to_string(),
        "/srv/Summrise".to_string(),
        "--port".to_string(),
        "19001".to_string(),
    ];
    let (name, flags) = parse_service_args(&args, "SummriseLaunch").unwrap();
    assert_eq!(name, "SummriseLaunch");
    assert_eq!(flags, args, "nothing but the name flag is consumed here");
}

/// C3: a supervised install must be armable without starting a second app. The launcher takes
/// the two console flags itself, persists them beside the install token, and the app reads that
/// file; the service argv does not need them.
#[test]
fn the_console_flags_are_split_from_the_launcher_args_and_persisted() {
    let args = vec![
        "--install".to_string(),
        "/srv/Summrise".to_string(),
        "--data".to_string(),
        "/var/lib/summrise".to_string(),
        "--console-url".to_string(),
        "https://console.example.test".to_string(),
        "--console-token-file".to_string(),
        "/var/lib/summrise/console-token.json".to_string(),
    ];

    let (rest, link) = split_console_args(&args).expect("the console flags parse");
    assert_eq!(
        rest,
        vec![
            "--install".to_string(),
            "/srv/Summrise".to_string(),
            "--data".to_string(),
            "/var/lib/summrise".to_string(),
        ],
        "the app's own flags are what is left for parse_config"
    );
    let link = link.expect("both flags make a console link");
    assert_eq!(link.url.as_deref(), Some("https://console.example.test"));
    assert_eq!(
        link.token_file.as_deref(),
        Some(Path::new("/var/lib/summrise/console-token.json"))
    );
    assert_eq!(
        (link.mesh_broker, link.mesh_relay, link.mesh_stun),
        (None, None, None),
        "an install with no mesh writes no mesh facts"
    );
}

/// A supervised install may join the mesh without a console, and vice versa: one file carries
/// both, and only the facts the operator named.
#[test]
fn the_mesh_flags_are_split_out_and_persisted_without_a_console() {
    let args = vec![
        "--install".to_string(),
        "/srv/Summrise".to_string(),
        "--data".to_string(),
        "/var/lib/summrise".to_string(),
        "--mesh-broker".to_string(),
        "http://127.0.0.1:8080".to_string(),
        "--mesh-relay".to_string(),
        "127.0.0.1:9000".to_string(),
        "--mesh-stun".to_string(),
        "203.0.113.10:3478".to_string(),
    ];

    let (rest, link) = split_console_args(&args).expect("the mesh flags parse");
    assert_eq!(
        rest,
        vec![
            "--install".to_string(),
            "/srv/Summrise".to_string(),
            "--data".to_string(),
            "/var/lib/summrise".to_string(),
        ],
        "the mesh flags reach the file, not the service argv"
    );
    let link = link.expect("the mesh facts make a link");
    assert_eq!(link.mesh_broker.as_deref(), Some("http://127.0.0.1:8080"));
    assert_eq!(link.mesh_relay.as_deref(), Some("127.0.0.1:9000"));
    assert_eq!(
        link.mesh_stun.as_deref(),
        Some("203.0.113.10:3478"),
        "the reflector reaches the file, not the service argv"
    );
    assert_eq!(
        (link.url, link.token_file),
        (None, None),
        "a mesh-only install names no console"
    );
}

#[test]
fn a_mesh_relay_without_a_broker_is_refused() {
    let args = vec!["--mesh-relay".to_string(), "127.0.0.1:9000".to_string()];
    let error =
        split_console_args(&args).expect_err("a relay with no rendezvous can never be reached");
    assert!(error.contains("--mesh-broker"), "{error}");
}

#[test]
fn a_mesh_stun_without_a_broker_is_refused() {
    let args = vec!["--mesh-stun".to_string(), "203.0.113.10:3478".to_string()];
    let error = split_console_args(&args)
        .expect_err("a reflector with nowhere to publish its address is a half-fact");
    assert!(error.contains("--mesh-broker"), "{error}");
}

#[test]
fn a_mesh_broker_without_a_relay_is_a_direct_only_link() {
    let args = vec![
        "--mesh-broker".to_string(),
        "http://127.0.0.1:8080".to_string(),
    ];
    let (rest, link) = split_console_args(&args).expect("a broker alone is complete");
    assert!(rest.is_empty());
    let link = link.expect("a broker alone makes a link");
    assert_eq!(link.mesh_broker.as_deref(), Some("http://127.0.0.1:8080"));
    assert_eq!(link.mesh_relay, None);
    assert_eq!(link.mesh_stun, None);
}

/// The launcher refuses a broker the rendezvous client would refuse later: the installer would
/// otherwise register a service that can only fail at startup, with the failure in the service
/// log rather than in the operator's `--install-service` output. `https` is a shape it accepts,
/// but only together with the pin that authenticates it.
#[test]
fn a_mesh_broker_that_is_not_an_http_origin_is_refused() {
    for broker in [
        "",
        "127.0.0.1:8080",
        "ftp://broker.example.test",
        "http://",
        "http://broker.example.test/path",
        "http://broker.example.test?query",
    ] {
        let args = vec!["--mesh-broker".to_string(), broker.to_string()];
        let error = split_console_args(&args)
            .expect_err("a broker origin the rendezvous cannot use is refused");
        assert!(
            error.contains("--mesh-broker"),
            "{broker:?} must be refused by the flag that names it: {error}"
        );
    }

    let https_without_pin = vec![
        "--mesh-broker".to_string(),
        "https://broker.example.test".to_string(),
    ];
    let error = split_console_args(&https_without_pin)
        .expect_err("an https broker without a pin is unauthenticated");
    assert!(error.contains("--mesh-broker-pin"), "{error}");

    let https_with_pin = vec![
        "--mesh-broker".to_string(),
        "https://broker.example.test:8443".to_string(),
        "--mesh-broker-pin".to_string(),
        "ab".repeat(32),
    ];
    let (rest, link) =
        split_console_args(&https_with_pin).expect("https with a pin is the TLS shape");
    assert!(rest.is_empty());
    let link = link.expect("the mesh facts make a link");
    assert_eq!(
        link.mesh_broker.as_deref(),
        Some("https://broker.example.test:8443")
    );
    assert_eq!(
        link.mesh_broker_pin.as_deref(),
        Some("ab".repeat(32).as_str())
    );
}

#[test]
fn a_pin_is_refused_without_a_broker_or_with_a_plaintext_one() {
    let pin = "ab".repeat(32);
    let pin_only = vec!["--mesh-broker-pin".to_string(), pin.clone()];
    let error = split_console_args(&pin_only).expect_err("a pin nothing dials is a half-fact");
    assert!(error.contains("--mesh-broker"), "{error}");

    let pin_with_http = vec![
        "--mesh-broker".to_string(),
        "http://127.0.0.1:8080".to_string(),
        "--mesh-broker-pin".to_string(),
        pin.clone(),
    ];
    let error = split_console_args(&pin_with_http)
        .expect_err("a pin with a plaintext broker would never be used");
    assert!(error.contains("--mesh-broker-pin"), "{error}");

    let next_without_pin = vec![
        "--mesh-broker".to_string(),
        "https://broker.example.test".to_string(),
        "--mesh-broker-pin-next".to_string(),
        pin,
    ];
    let error =
        split_console_args(&next_without_pin).expect_err("a rotation pin needs a current one");
    assert!(error.contains("--mesh-broker-pin"), "{error}");
}

/// The relay is a socket address in the app, so the launcher refuses the same spellings rather
/// than persisting one that can only fail when the service next starts.
#[test]
fn a_mesh_relay_that_is_not_a_socket_address_is_refused() {
    let args = vec![
        "--mesh-broker".to_string(),
        "http://127.0.0.1:8080".to_string(),
        "--mesh-relay".to_string(),
        "not-an-address".to_string(),
    ];
    let error = split_console_args(&args)
        .expect_err("a relay the app cannot dial is refused before it is persisted");
    assert!(error.contains("--mesh-relay"), "{error}");
}

/// The reflector is a socket address in the app, so the launcher refuses the same spellings
/// rather than persisting one that can only fail when the service next starts.
#[test]
fn a_mesh_stun_that_is_not_a_socket_address_is_refused() {
    let args = vec![
        "--mesh-broker".to_string(),
        "http://127.0.0.1:8080".to_string(),
        "--mesh-stun".to_string(),
        "not-an-address".to_string(),
    ];
    let error = split_console_args(&args)
        .expect_err("a reflector the app cannot dial is refused before it is persisted");
    assert!(error.contains("--mesh-stun"), "{error}");
}

/// An unknown flag is not a launcher flag and must still reach `parse_config`, which refuses it
/// by name. Splitting the remote flags must not become a place unknown arguments disappear.
#[test]
fn an_unknown_flag_still_reaches_parse_config_and_is_refused() {
    let args = vec![
        "--install".to_string(),
        "/srv/Summrise".to_string(),
        "--mesh-broker".to_string(),
        "http://127.0.0.1:8080".to_string(),
        "--bogus".to_string(),
        "value".to_string(),
    ];

    let (rest, link) = split_console_args(&args).expect("the known flags parse");
    assert!(link.is_some(), "the mesh flag is still persisted");
    let error = parse_config(&rest, Path::new("/opt/Summrise"), None)
        .expect_err("the unknown flag is not a launcher flag");
    assert!(error.contains("--bogus"), "{error}");
}

#[test]
fn a_lone_console_flag_is_a_configuration_error() {
    let args = vec![
        "--console-url".to_string(),
        "https://console.example.test".to_string(),
    ];
    let error = split_console_args(&args).expect_err("a URL without a token file is incomplete");
    assert!(error.contains("--console-token-file"), "{error}");
}

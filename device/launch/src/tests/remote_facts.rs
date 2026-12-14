use super::*;

#[test]
fn a_mesh_only_link_is_written_without_console_fields() {
    let tmp = TempDir::new("mesh-link");
    let data = tmp.path().join("data");
    let link = ConsoleLink {
        url: None,
        token_file: None,
        mesh_broker: Some("http://127.0.0.1:8080".to_string()),
        mesh_relay: Some("127.0.0.1:9000".to_string()),
        mesh_stun: Some("203.0.113.10:3478".to_string()),
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: None,
        files_shared_root: None,
    };

    write_console_link(&data, &link).expect("the mesh link is writable");

    let written = fs::read_to_string(console_link(&data)).expect("the link is readable");
    let parsed: serde_json::Value = serde_json::from_str(&written).expect("the link is JSON");
    assert_eq!(parsed["mesh_broker"], "http://127.0.0.1:8080");
    assert_eq!(parsed["mesh_relay"], "127.0.0.1:9000");
    assert_eq!(parsed["mesh_stun"], "203.0.113.10:3478");
    assert!(
        parsed.get("url").is_none() && parsed.get("token_file").is_none(),
        "a mesh-only install names no console: {written}"
    );
    let round_trip: ConsoleLink =
        serde_json::from_str(&written).expect("the link the app reads is this type");
    assert_eq!(
        round_trip, link,
        "the file round-trips through the same type"
    );
}

/// The `--install-service` link path: the three mesh flags are split from the launcher argv,
/// prepared for persistence, and written together. This is the same pure path the Windows
/// installer calls before registering the service.
#[test]
fn an_install_service_link_with_three_mesh_flags_writes_all_three() {
    let args = vec![
        "--mesh-broker".to_string(),
        "http://127.0.0.1:8080".to_string(),
        "--mesh-relay".to_string(),
        "127.0.0.1:9000".to_string(),
        "--mesh-stun".to_string(),
        "203.0.113.10:3478".to_string(),
    ];
    let (rest, link) = split_console_args(&args).expect("the three mesh flags parse");
    assert!(rest.is_empty(), "the launcher owns all three flags");
    let link = link.expect("three mesh flags make a link");

    let tmp = TempDir::new("install-service-three-mesh");
    let data = tmp.path().join("data");
    let link = link_to_persist(&data, &link).expect("the link is prepared");
    write_console_link(&data, &link).expect("the link is written");

    let written: ConsoleLink = serde_json::from_str(
        &fs::read_to_string(console_link(&data)).expect("the link is readable"),
    )
    .expect("the link is the launcher's type");
    assert_eq!(
        written.mesh_broker.as_deref(),
        Some("http://127.0.0.1:8080")
    );
    assert_eq!(written.mesh_relay.as_deref(), Some("127.0.0.1:9000"));
    assert_eq!(written.mesh_stun.as_deref(), Some("203.0.113.10:3478"));
}

#[test]
fn a_files_shared_root_is_split_and_persisted() {
    let tmp = TempDir::new("files-shared-link");
    let shared_root = tmp.path().join("shared");
    let args = vec![
        "--files-shared-root".to_string(),
        shared_root.to_str().expect("UTF-8 path").to_owned(),
    ];
    let (rest, link) = split_console_args(&args).expect("the files root parses");
    assert!(rest.is_empty(), "the launcher owns the files flag");
    let link = link.expect("a files root alone is a link to persist");
    assert_eq!(
        link.files_shared_root.as_deref(),
        Some(shared_root.as_path())
    );

    let data = tmp.path().join("data");
    let prepared = link_to_persist(&data, &link).expect("the root is made absolute");
    write_console_link(&data, &prepared).expect("the link is written");
    let written: ConsoleLink = serde_json::from_str(
        &fs::read_to_string(console_link(&data)).expect("the link is readable"),
    )
    .expect("the link is the launcher's type");
    assert_eq!(
        written.files_shared_root.as_deref(),
        Some(shared_root.as_path())
    );
}

/// A rewrite that names the mesh but not a reflector must carry the installed one forward:
/// dropping it would silently disable the direct path the previous install configured.
#[test]
fn a_mesh_rewrite_keeps_the_persisted_stun_reflector() {
    let tmp = TempDir::new("mesh-stun-preserve");
    let data = tmp.path().join("data");
    let installed = ConsoleLink {
        url: None,
        token_file: None,
        mesh_broker: Some("http://127.0.0.1:8080".to_string()),
        mesh_relay: Some("127.0.0.1:9000".to_string()),
        mesh_stun: Some("203.0.113.10:3478".to_string()),
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: None,
        files_shared_root: None,
    };
    write_console_link(&data, &installed).expect("the installed link is writable");

    let rewrite = ConsoleLink {
        url: None,
        token_file: None,
        mesh_broker: Some("http://127.0.0.1:9090".to_string()),
        mesh_relay: Some("127.0.0.1:9001".to_string()),
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: None,
        files_shared_root: None,
    };
    let prepared = link_to_persist(&data, &rewrite).expect("the rewrite is prepared");
    assert_eq!(
        prepared.mesh_stun.as_deref(),
        Some("203.0.113.10:3478"),
        "the reflector survives a broker/relay rewrite"
    );
    write_console_link(&data, &prepared).expect("the rewrite is writable");
    let written: ConsoleLink = serde_json::from_str(
        &fs::read_to_string(console_link(&data)).expect("the link is readable"),
    )
    .expect("the link is the launcher's type");
    assert_eq!(written.mesh_stun.as_deref(), Some("203.0.113.10:3478"));

    let replaced = ConsoleLink {
        mesh_stun: Some("198.51.100.20:3478".to_string()),
        ..rewrite
    };
    let prepared = link_to_persist(&data, &replaced).expect("the replacement is prepared");
    assert_eq!(
        prepared.mesh_stun.as_deref(),
        Some("198.51.100.20:3478"),
        "a named reflector replaces the installed one"
    );
}

/// A rewrite that names the mesh but not the pins must carry the installed trust forward:
/// dropping it would lock every client out of a TLS broker.
#[test]
fn a_mesh_rewrite_keeps_the_persisted_pins() {
    let tmp = TempDir::new("mesh-pin-preserve");
    let data = tmp.path().join("data");
    let pin = "ab".repeat(32);
    let pin_next = "cd".repeat(32);
    let installed = ConsoleLink {
        url: None,
        token_file: None,
        mesh_broker: Some("https://broker.example.test:8443".to_string()),
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: Some(pin.clone()),
        mesh_broker_pin_next: Some(pin_next.clone()),
        mesh_broker_allow_insecure: Some(true),
        files_shared_root: None,
    };
    write_console_link(&data, &installed).expect("the installed link is writable");

    let rewrite = ConsoleLink {
        url: None,
        token_file: None,
        mesh_broker: Some("https://broker.example.test:8443".to_string()),
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: None,
        files_shared_root: None,
    };
    let prepared = link_to_persist(&data, &rewrite).expect("the rewrite is prepared");
    assert_eq!(prepared.mesh_broker_pin.as_deref(), Some(pin.as_str()));
    assert_eq!(
        prepared.mesh_broker_pin_next.as_deref(),
        Some(pin_next.as_str())
    );
    assert_eq!(prepared.mesh_broker_allow_insecure, Some(true));

    write_console_link(&data, &prepared).expect("the rewrite is writable");
    let written: ConsoleLink = serde_json::from_str(
        &fs::read_to_string(console_link(&data)).expect("the link is readable"),
    )
    .expect("the link is the launcher's type");
    assert_eq!(written.mesh_broker_pin, Some(pin));
    assert_eq!(written.mesh_broker_pin_next, Some(pin_next));
}

/// The insecure opt-in is a bare switch; it is persisted as a JSON boolean for the app.
#[test]
fn the_allow_insecure_switch_is_persisted_as_a_boolean() {
    let args = vec![
        "--mesh-broker".to_string(),
        "http://10.0.0.5:8080".to_string(),
        "--mesh-broker-allow-insecure".to_string(),
    ];
    let (rest, link) = split_console_args(&args).expect("the switch parses");
    assert!(rest.is_empty(), "the switch is a launcher flag: {rest:?}");
    let link = link.expect("the mesh fact makes a link");
    assert_eq!(link.mesh_broker_allow_insecure, Some(true));

    let tmp = TempDir::new("mesh-allow-insecure");
    let data = tmp.path().join("data");
    write_console_link(&data, &link).expect("the link is writable");
    let written: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(console_link(&data)).expect("the link is readable"),
    )
    .expect("the link is JSON");
    assert_eq!(written["mesh_broker_allow_insecure"], true);
}

/// A console-only rewrite must not graft a reflector onto a link with no broker: the app would
/// refuse the file as a half-fact.
#[test]
fn a_console_only_rewrite_does_not_graft_a_mesh_stun() {
    let tmp = TempDir::new("mesh-stun-no-graft");
    let data = tmp.path().join("data");
    write_console_link(
        &data,
        &ConsoleLink {
            url: None,
            token_file: None,
            mesh_broker: Some("http://127.0.0.1:8080".to_string()),
            mesh_relay: None,
            mesh_stun: Some("203.0.113.10:3478".to_string()),
            mesh_broker_pin: None,
            mesh_broker_pin_next: None,
            mesh_broker_allow_insecure: None,
            files_shared_root: None,
        },
    )
    .expect("the installed link is writable");

    let rewrite = ConsoleLink {
        url: Some("https://console.example.test".to_string()),
        token_file: Some(data.join("console-token.json")),
        mesh_broker: None,
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: None,
        files_shared_root: None,
    };
    let prepared = link_to_persist(&data, &rewrite).expect("the rewrite is prepared");
    assert_eq!(prepared.mesh_stun, None);
}

/// Every combination of the two features is written as the file describes: the fields the
/// operator named are present, and every absent field is omitted rather than written as null.
#[test]
fn every_combination_of_remote_facts_is_written_with_only_the_named_fields() {
    let console = [
        "--console-url",
        "https://console.example.test",
        "--console-token-file",
        "/var/lib/summrise/console-token.json",
    ];
    let mesh = [
        "--mesh-broker",
        "http://127.0.0.1:8080",
        "--mesh-relay",
        "127.0.0.1:9000",
        "--mesh-stun",
        "203.0.113.10:3478",
    ];
    let cases: [(&str, Vec<&str>, &[&str]); 5] = [
        ("console only", console.to_vec(), &["url", "token_file"]),
        (
            "mesh only",
            mesh.to_vec(),
            &["mesh_broker", "mesh_relay", "mesh_stun"],
        ),
        (
            "console and mesh",
            console.iter().chain(mesh.iter()).copied().collect(),
            &[
                "url",
                "token_file",
                "mesh_broker",
                "mesh_relay",
                "mesh_stun",
            ],
        ),
        (
            "broker without relay",
            vec!["--mesh-broker", "http://127.0.0.1:8080"],
            &["mesh_broker"],
        ),
        (
            "broker and reflector without relay",
            vec![
                "--mesh-broker",
                "http://127.0.0.1:8080",
                "--mesh-stun",
                "203.0.113.10:3478",
            ],
            &["mesh_broker", "mesh_stun"],
        ),
    ];

    for (label, args, expected) in cases {
        let args: Vec<String> = args.into_iter().map(str::to_owned).collect();
        let (rest, link) = split_console_args(&args).expect(label);
        assert!(rest.is_empty(), "{label}: the launcher owns these flags");
        let link = link.unwrap_or_else(|| panic!("{label}: a named fact makes a link"));

        let tmp = TempDir::new(&format!("link-{}", label.replace(' ', "-")));
        let data = tmp.path().join("data");
        write_console_link(&data, &link).expect(label);
        let written = fs::read_to_string(console_link(&data)).expect(label);
        let parsed: serde_json::Value = serde_json::from_str(&written).expect(label);

        let mut keys: Vec<&str> = parsed
            .as_object()
            .expect(label)
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        let mut expected = expected.to_vec();
        expected.sort_unstable();
        assert_eq!(
            keys, expected,
            "{label}: absent facts are omitted: {written}"
        );
    }
}

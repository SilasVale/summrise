use super::*;

#[test]
fn the_console_link_is_written_beside_the_install_token() {
    let tmp = TempDir::new("console-link");
    let data = tmp.path().join("data");
    let link = ConsoleLink {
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

    write_console_link(&data, &link).expect("the console link is writable");

    let path = console_link(&data);
    let written = fs::read_to_string(&path).expect("the console link is readable");
    let parsed: serde_json::Value =
        serde_json::from_str(&written).expect("the console link is JSON");
    assert_eq!(parsed["url"], "https://console.example.test");
    assert_eq!(
        parsed["token_file"],
        serde_json::json!(link
            .token_file
            .as_deref()
            .expect("the fixture names a token file")
            .to_string_lossy()),
        "the file names the token file the console registration was written to"
    );
    assert!(
        parsed.get("mesh_broker").is_none()
            && parsed.get("mesh_relay").is_none()
            && parsed.get("mesh_stun").is_none(),
        "an install with no mesh writes no mesh fact at all, not null: {written}"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path)
            .expect("the link's metadata")
            .permissions()
            .mode();
        assert_eq!(
            mode & 0o777,
            0o600,
            "the console token path is a credential; the link must be owner-only"
        );
    }
}

#[test]
fn a_foreign_registration_names_its_service_for_the_dispatcher() {
    // A service created by `sc.exe` under another name must appear in the dispatcher's table by
    // that name, or StartServiceCtrlDispatcher refuses the start with ERROR_SERVICE_NOT_IN_EXE.
    let args = vec![
        "--service-name".to_string(),
        "SummriseDeviceTest".to_string(),
        "--install".to_string(),
        r"C:\Summrise".to_string(),
        "--data".to_string(),
        r"C:\Summrise\data".to_string(),
        "--port".to_string(),
        "19002".to_string(),
    ];
    let (name, flags) = parse_service_args(&args, "SummriseLaunch").unwrap();
    assert_eq!(name, "SummriseDeviceTest");
    assert_eq!(
        flags,
        vec![
            "--install".to_string(),
            r"C:\Summrise".to_string(),
            "--data".to_string(),
            r"C:\Summrise\data".to_string(),
            "--port".to_string(),
            "19002".to_string(),
        ]
    );
    // And the flags that remain are the ones parse_config accepts.
    let config = parse_config(&flags, Path::new("/opt/Summrise"), None).unwrap();
    assert_eq!(config.install, Path::new(r"C:\Summrise"));
    assert_eq!(config.port, 19002);
}

#[test]
fn a_service_name_flag_without_a_value_is_an_error() {
    let args = vec!["--service-name".to_string()];
    assert!(parse_service_args(&args, "SummriseLaunch").is_err());
}

/// A valid state document carrying exactly one rolled-back artifact.
fn state_document_with_rolled_back(sha256: &str, version: &str, at_ms: u64) -> String {
    json!({
        "schema": 1,
        "install": {
            "dir": r"C:\Summrise",
            "version": "1.0.0",
            "channel": "stable",
        },
        "baseline": {
            "version": "1.0.0",
            "sha256": "0".repeat(64),
            "exe": r"C:\Summrise\baseline\current\summrise-device.exe",
        },
        "service": {
            "state": "stopped",
            "pid": 0,
            "startedAt": "2023-11-14T22:13:20Z",
        },
        "lastVerdict": {
            "ts": "2023-11-14T22:13:20Z",
            "outcome": "needs_attention",
            "detail": "rolled back from 2.0.3",
        },
        "sessions": [],
        "update": {"phase": "idle", "to": null},
        "rolledBack": [{
            "sha256": sha256,
            "version": version,
            "atMs": at_ms,
        }],
    })
    .to_string()
}

#[test]
fn the_launcher_reads_the_rollback_memory_from_the_state_document() {
    let tmp = TempDir::new("rollback-memory");
    let data = tmp.path().join("data");
    fs::create_dir_all(&data).expect("create the data directory");
    let sha256 = "ab".repeat(32);
    fs::write(
        data.join(STATE_FILE),
        state_document_with_rolled_back(&sha256, "2.0.3", 1_700_000_000_000),
    )
    .expect("the fixture state is writable");

    let found = remembered_rollback(&data, &sha256.to_ascii_uppercase())
        .expect("the state document is readable")
        .expect("the digest is in the memory");
    assert_eq!(found.sha256, sha256);
    assert_eq!(found.version, "2.0.3");
    assert_eq!(found.at_ms, 1_700_000_000_000);
    assert_eq!(
        remembered_rollback(&data, &"cd".repeat(32)).expect("the state is readable"),
        None,
        "a digest the device did not roll back is not remembered"
    );
}

#[test]
fn a_missing_state_document_is_reported_not_treated_as_an_empty_memory() {
    let tmp = TempDir::new("rollback-missing");
    let data = tmp.path().join("data");
    fs::create_dir_all(&data).expect("create the data directory");

    let error = remembered_rollback(&data, &"ab".repeat(32))
        .expect_err("a missing state document is not an empty rollback list");
    assert!(
        error.contains(STATE_FILE) && error.contains(&data.display().to_string()),
        "the refusal names the document and the directory: {error}"
    );
}

#[test]
fn the_operator_override_is_appended_to_the_audit_log() {
    let tmp = TempDir::new("operator-audit");
    let data = tmp.path().join("data");
    let sha256 = "ef".repeat(32);

    append_operator_rollback_event(&data, "2.0.3", &sha256, 1_700_000_000_000)
        .expect("the audit log is writable");

    let text = fs::read_to_string(data.join("events.jsonl")).expect("the audit line is on disk");
    let line: serde_json::Value =
        serde_json::from_str(text.lines().next().expect("the audit line exists"))
            .expect("the audit line is JSON");
    assert_eq!(line["event"], "operator_apply_rolled_back");
    assert_eq!(line["version"], "2.0.3");
    assert_eq!(line["sha256"], json!(sha256));
    assert_eq!(line["rolled_back_at_ms"], 1_700_000_000_000u64);
    assert!(
        line["ts_ms"].as_u64().is_some_and(|ts| ts > 0),
        "the audit line carries when the operator overrode the memory: {line}"
    );
}

#[test]
fn a_service_name_that_would_swallow_the_next_flag_is_an_error() {
    // `--service-name --install …` must not name the service `--install` and then lose the
    // install directory; the flag's value is a name, not a flag.
    let args = vec!["--service-name".to_string(), "--install".to_string()];
    assert!(parse_service_args(&args, "SummriseLaunch").is_err());
    let empty = vec!["--service-name".to_string(), String::new()];
    assert!(parse_service_args(&empty, "SummriseLaunch").is_err());
}

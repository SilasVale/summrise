//! The operator apply override: an unhealthy signed candidate is refused before switching.

use super::*;

/// The operator-only `--apply` override audits the remembered digest, then proves the candidate
/// before touching its owner. An unhealthy release-signed cmd.exe is refused on a scratch port;
/// the flat stopped installation and its original rollback memory must remain untouched.
/// The supervisor-driven lifecycle above separately proves real rollback result publication.
#[test]
fn an_operator_apply_override_refuses_an_unhealthy_candidate_before_switching() {
    require_fixture_key();
    require_no_product_service();

    let mut fixture = Fixture::new("apply-rollback");
    fixture.prepare_baseline();

    let broken = copy_release(&fixture.root, "cmd-apply-0.3.0.exe", &system32("cmd.exe"));
    let broken_bytes = fs::read(&broken).expect("read the broken artifact");
    let broken_sha = sha256_bytes(&broken_bytes);
    let sidecar = release_signed_sidecar(ROLLBACK_VERSION, "stable", &broken_sha);
    let sidecar_path = fixture.root.join("apply-0.3.0.json");
    save_sidecar(&sidecar_path, &sidecar).expect("write the staged sidecar");

    // I3: the state document remembers this exact artifact failing here. `--apply` must warn and
    // audit, and must not block — the operator is the last resort.
    let remembered_at = 1_700_000_000_000u64;
    fs::write(
        fixture.data.join("state.json"),
        json!({
            "schema": 1,
            "install": {
                "dir": fixture.install.display().to_string(),
                "version": BASELINE_VERSION,
                "channel": "stable",
            },
            "baseline": {
                "version": BASELINE_VERSION,
                "sha256": fixture.baseline_sha,
                "exe": baseline_exe(&fixture.install).display().to_string(),
            },
            "service": {
                "state": "stopped",
                "pid": 0,
                "startedAt": "2023-11-14T22:13:20Z",
            },
            "lastVerdict": {
                "ts": "2023-11-14T22:13:20Z",
                "outcome": "needs_attention",
                "detail": "rolled back from 0.3.0",
            },
            "sessions": [],
            "update": {"phase": "idle", "to": null},
            "rolledBack": [{
                "sha256": broken_sha,
                "version": ROLLBACK_VERSION,
                "atMs": remembered_at,
            }],
            "repairOffset": 0,
        })
        .to_string(),
    )
    .expect("the rollback memory fixture is writable");

    let snapshots = [
        app_exe(&fixture.install),
        baseline_exe(&fixture.install),
        baseline_sidecar(&fixture.install),
        fixture.data.join("state.json"),
    ]
    .map(|path| {
        let bytes = fs::read(&path)
            .unwrap_or_else(|error| panic!("cannot snapshot {}: {error}", path.display()));
        (path, bytes)
    });
    let absent = [
        summrise_launch::current_pointer(&fixture.install),
        summrise_launch::previous_pointer(&fixture.install),
        swap_request(&fixture.install),
        swap_result(&fixture.install),
        app_pid_file(&fixture.data),
    ];
    for path in &absent {
        assert!(
            !path.try_exists().unwrap_or_else(|error| {
                panic!(
                    "cannot check initial absence of {}: {error}",
                    path.display()
                )
            }),
            "the flat stopped fixture initially has no {}",
            path.display()
        );
    }
    assert!(
        fixture.launcher.is_none(),
        "no owner was started for this fixture"
    );

    // File capture and the existing deadline retain diagnostics even if the candidate cannot serve.
    let logs = fixture.root.join("logs");
    fs::create_dir_all(&logs).expect("create the log directory");
    let stdout_path = logs.join("apply.out");
    let stderr_path = logs.join("apply.err");
    let mut command = Command::new(launcher_exe());
    command
        .arg("--apply")
        .arg(&broken)
        .arg(&sidecar_path)
        .arg("--install")
        .arg(&fixture.install)
        .arg("--data")
        .arg(&fixture.data)
        .arg("--port")
        .arg(fixture.port.to_string());
    let (status, stdout, stderr) =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_captured(
                command,
                &stdout_path,
                &stderr_path,
                Duration::from_secs(120),
            )
        }))
        .unwrap_or_else(|payload| {
            let reason = payload
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| payload.downcast_ref::<&str>().copied())
                .unwrap_or("non-text capture panic");
            let stdout = fs::read_to_string(&stdout_path)
                .unwrap_or_else(|error| format!("cannot read {}: {error}", stdout_path.display()));
            let stderr = fs::read_to_string(&stderr_path)
                .unwrap_or_else(|error| format!("cannot read {}: {error}", stderr_path.display()));
            panic!(
            "--apply capture failed: {reason}; owned fixture {} port {}; candidate {} sha256 {}\n\
             --- stdout ---\n{stdout}\n--- stderr ---\n{stderr}",
            fixture.root.display(), fixture.port, ROLLBACK_VERSION, broken_sha
        );
        });
    fixture.last_stderr = Some(stderr_path.clone());
    let observations: Vec<_> = snapshots
        .iter()
        .map(|(path, _)| path)
        .chain(absent.iter())
        .map(|path| {
            format!(
                "{}: {:?}",
                path.display(),
                fs::metadata(path).map(|metadata| (metadata.is_file(), metadata.len()))
            )
        })
        .collect();
    let context = format!(
        "owned fixture {} (install {}, data {}, port {}); candidate {} sha256 {}; status {status}\n\
         owned paths:\n{}\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}",
        fixture.root.display(),
        fixture.install.display(),
        fixture.data.display(),
        fixture.port,
        ROLLBACK_VERSION,
        broken_sha,
        observations.join("\n")
    );
    assert_eq!(
        status.code(),
        Some(1),
        "--apply refuses the candidate; {context}"
    );
    assert!(
        stderr.contains("version 0.3.0 failed its health check and was not made current")
            && stderr.contains("scratch port"),
        "the refusal must be the scratch health check, not an earlier failure; {context}"
    );
    assert!(
        stderr.contains("was rolled back on this device")
            && stderr.contains(&broken_sha)
            && stderr.contains(&format!(
                "version {ROLLBACK_VERSION}, at {remembered_at} ms"
            )),
        "the separate warning names the original rollback memory being overridden; {context}"
    );
    let audit = fs::read_to_string(fixture.data.join("events.jsonl"))
        .unwrap_or_else(|error| panic!("cannot read the operator audit: {error}; {context}"));
    let override_line = audit
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|line| line["event"] == "operator_apply_rolled_back")
        .unwrap_or_else(|| panic!("no operator override in the audit log:\n{audit}\n{context}"));
    assert_eq!(override_line["sha256"], json!(broken_sha), "{context}");
    assert_eq!(override_line["version"], ROLLBACK_VERSION, "{context}");
    assert_eq!(
        override_line["rolled_back_at_ms"], remembered_at,
        "{context}"
    );

    for (path, before) in &snapshots {
        let after = fs::read(path)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}; {context}", path.display()));
        assert!(
            after == *before,
            "{} changed (before SHA256 {}, after SHA256 {}); {context}",
            path.display(),
            sha256_bytes(before),
            sha256_bytes(&after)
        );
    }
    for path in &absent {
        let exists = path.try_exists().unwrap_or_else(|error| {
            panic!(
                "cannot check {} after refusal: {error}; {context}",
                path.display()
            )
        });
        assert!(!exists, "{} must remain absent; {context}", path.display());
    }
    let candidate = summrise_launch::inspect_version(&fixture.install, ROLLBACK_VERSION)
        .unwrap_or_else(|error| panic!("cannot inspect the staged candidate: {error}; {context}"));
    assert_eq!(candidate.name, ROLLBACK_VERSION, "{context}");
    assert_eq!(candidate.sidecar.version, ROLLBACK_VERSION, "{context}");
    assert_eq!(candidate.sidecar.sha256, broken_sha, "{context}");
    let staged_sha = sha256_file(&candidate.exe)
        .unwrap_or_else(|error| panic!("cannot hash the staged candidate: {error}; {context}"));
    assert_eq!(staged_sha, broken_sha, "{context}");

    let state_bytes = fs::read(fixture.data.join("state.json"))
        .unwrap_or_else(|error| panic!("cannot read unchanged state: {error}; {context}"));
    let state_text = std::str::from_utf8(&state_bytes)
        .unwrap_or_else(|error| panic!("state is not UTF-8: {error}; {context}"));
    let state = State::parse(state_text)
        .unwrap_or_else(|error| panic!("cannot parse unchanged state: {error}; {context}"));
    let remembered = state
        .rolled_back
        .iter()
        .find(|artifact| artifact.version == ROLLBACK_VERSION)
        .unwrap_or_else(|| panic!("original rollback memory disappeared; {context}"));
    assert_eq!(remembered.sha256, broken_sha, "{context}");
    assert_eq!(remembered.version, ROLLBACK_VERSION, "{context}");
    assert_eq!(remembered.at_ms, remembered_at, "{context}");

    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| fixture.wait_health_down()))
            .is_ok(),
        "the refused candidate must not leave an app on the fixture health port; {context}"
    );
    let root = fixture.root.clone();
    drop(fixture);
    let remains = root.try_exists().unwrap_or_else(|error| {
        panic!(
            "cannot confirm cleanup of {}: {error}; {context}",
            root.display()
        )
    });
    assert!(
        !remains,
        "the temporary install tree survived cleanup: {}; {context}",
        root.display()
    );
}

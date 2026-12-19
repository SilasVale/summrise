//! The install lifecycle: a verified baseline, a supervised app, repair, update and rollback.

use super::*;

#[test]
fn the_device_is_installed_supervised_repaired_and_updated() {
    require_fixture_key();

    let mut fixture = Fixture::new("lifecycle");
    fixture.prepare_baseline();
    let baseline_sha = fixture.baseline_sha.clone();
    // The lifecycle round trips below exercise the installed app's Task/MCP surfaces with no
    // operator sitting at the page. Seed the empty confirmation policy so the default ask tools
    // (`files.write`, `files.mkdir`, `terminal.write`) run without an approval decision; the
    // policy mechanism itself is exercised by the runtime gates, not by this install lane.
    fs::write(
        fixture.data.join("approval-policy.json"),
        r#"{"v":1,"revision":1,"updated_at_ms":1,"default":{"ask_tools":[],"browser_actions":"allow"},"clients":{}}"#,
    )
    .expect("seed the empty confirmation policy");

    // 1. A verified install starts from `baseline\current` (F2), and health reports the release
    //    version the supervisor passed on the child's argv (F4/F6), twice in a row.
    fixture.start_launcher();
    let first = fixture.wait_healthy_version(BASELINE_VERSION);
    let pid = assert_health(&first, BASELINE_VERSION);

    // 2. The install token is the only way to the state document (design §9.1, §4.3 rule 1).
    let (status, body) = http_get(fixture.port, "/api/state", None).expect("query /api/state");
    assert_eq!(
        status, 401,
        "without the install token /api/state must be 401, not {status}: {body}"
    );
    let (status, body) =
        http_get(fixture.port, "/api/state", Some(&fixture.token)).expect("query /api/state");
    assert_eq!(status, 200, "with the install token: {body}");
    let state = State::parse(&body).unwrap_or_else(|error| {
        panic!("GET /api/state did not answer with a state document ({error}): {body}")
    });
    assert_eq!(state.schema, SCHEMA_VERSION, "the document's schema");
    assert_eq!(
        Path::new(&state.install.dir),
        fixture.install.as_path(),
        "the document names the install it runs from"
    );
    assert_eq!(
        state.install.version, BASELINE_VERSION,
        "the document's version is the release the supervisor booted, not the crate version"
    );
    assert_eq!(
        state.baseline.version, BASELINE_VERSION,
        "the baseline facts follow the same release"
    );
    assert_eq!(
        state.baseline.sha256, baseline_sha,
        "the document names the digest of the current generation"
    );
    assert_eq!(state.service.pid, pid, "the document names the live pid");

    // 3. The MCP surface through the installed app: rmcp's own client lists the default core
    //    profile and round-trips one file, and the server's audit file records exactly those calls.
    //    Keyed and elevated-free: no service is started for this.
    mcp_files_round_trip(&fixture);

    // 4. The first session capability through the same app: a real ConPTY. `cmd.exe` is typed at
    //    over `/mcp`, its own output is read back with the cursor, the session is resized and
    //    closed, and `/api/state` lists it for exactly its life. Also keyed and elevated-free.
    mcp_conpty_round_trip(&fixture);

    // 5. The browser capability through the same app: a real headless Chrome starts, its one page
    //    is listed, a `data:` document is opened and its title read, the tab is navigated to
    //    `about:blank` and read back, a PNG is captured, the tab is closed, and the browser is
    //    stopped with no `chrome.exe` left naming the fixture's profile. Same keyed, elevated-free
    //    app; a browserless runner fails by name rather than skipping.
    mcp_browser_round_trip(&fixture);

    // 6. Stop the supervisor: the kill-on-close job must take the app with it, or the next start
    //    would find the port held by an orphan (which `stop_launcher` itself asserts).
    fixture.stop_launcher();
    let app = app_exe(&fixture.install);

    // 7. Self-repair: delete the app; the launcher's start-up step copies `current` back before
    //    starting anything (F2 — the process that repairs the app cannot be the app). Windows
    //    releases an exited process's image a moment after the port closes, so a sharing violation
    //    here is the teardown, not a product failure; retry it rather than flake. `previous` may be
    //    absent at this point (a fresh install has only `current`), which is why nothing asserts it.
    remove_file_when_released(&app);
    assert!(!app.exists(), "the app binary really is gone");
    fixture.start_launcher();
    let second = fixture.wait_healthy_version(BASELINE_VERSION);
    let second_pid = assert_health(&second, BASELINE_VERSION);
    assert_ne!(
        second_pid, pid,
        "health is answered by the restarted app, not the killed one"
    );
    assert_eq!(
        fs::read(&app).expect("read the restored app"),
        fs::read(baseline_exe(&fixture.install)).expect("read the current generation"),
        "the launcher restored the current generation byte for byte"
    );
    assert_eq!(
        sha256_file(&app).expect("hash the restored app"),
        baseline_sha,
        "the restored app is the baseline the sidecar names"
    );
    let log = fixture.stderr_text();
    assert!(
        log.contains("restored"),
        "the launcher says it restored the app; its stderr was:\n{log}"
    );

    // I3: the repair is a machine record, not a stderr sentence. The launcher wrote one line; the
    // app consumed it at start into `lastVerdict` and `events.jsonl`, and remembered the offset.
    let repair_log = fixture.install.join("repair.log");
    let repairs = fs::read_to_string(&repair_log).unwrap_or_else(|error| {
        panic!(
            "the launcher did not write {}: {error}",
            repair_log.display()
        )
    });
    assert_eq!(
        repairs.lines().count(),
        1,
        "one deleted-exe repair is one repair record: {repairs}"
    );
    let record: Value = serde_json::from_str(repairs.trim()).expect("the repair record is JSON");
    assert_eq!(record["kind"], "repaired");
    assert_eq!(record["from"], "baseline");
    assert_eq!(
        record["sha256"], baseline_sha,
        "the record names the bytes that were restored: {record}"
    );
    let (status, body) = http_get(fixture.port, "/api/state", Some(&fixture.token))
        .expect("query /api/state after the repair");
    assert_eq!(status, 200, "the repaired device serves its state: {body}");
    let repaired = State::parse(&body).expect("the app writes the state document");
    assert_eq!(
        repaired.last_verdict.outcome,
        VerdictOutcome::Repaired,
        "the repair is the last verdict: {:?}",
        repaired.last_verdict
    );
    assert_eq!(repaired.last_verdict.detail, "repaired from baseline");
    assert!(
        repaired.repair_offset > 0,
        "the document records how far it consumed the repair log"
    );
    let events = fs::read_to_string(fixture.data.join("events.jsonl"))
        .expect("the device's event log is written");
    assert!(
        events
            .lines()
            .any(|line| line.contains("\"event\":\"repaired_from_baseline\"")),
        "the event log carries the same repair the verdict names: {events}"
    );

    // 8. A real update, end to end (F8). The artifact and its manifest are signed with the fixture
    //    key; the REAL device stager verifies them, writes `<install>\summrise-device.new.exe` and
    //    its sidecar, writes the request and waits for the supervisor. The supervisor validates the
    //    pair, swaps, proves version 0.2.0 through two health probes and commits the generation.
    //    The binary bytes do not change: the release version comes from the argv and the committed
    //    sidecar (F6), so this is an update of the signed facts, not a different executable.
    let artifact = copy_release(&fixture.root, "summrise-device-0.2.0.exe", &device_exe());
    let artifact_bytes = fs::read(&artifact).expect("read the 0.2.0 artifact");
    let manifest = signed_manifest(UPDATED_VERSION, "stable", &artifact_bytes, BASELINE_VERSION);
    let manifest_path = fixture.root.join("releases").join("0.2.0.json");
    write_manifest(&manifest_path, &manifest);

    let output = stage(&fixture.install, &artifact, &manifest_path);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "the real stage + supervisor swap must apply {UPDATED_VERSION}; stdout was:\n{stdout}\n\
         stderr was:\n{stderr}\n--- launcher stderr ---\n{}",
        fixture.stderr_text()
    );
    assert!(
        stdout.contains(&format!("applied {UPDATED_VERSION}")),
        "the stager reports the supervisor's outcome; stdout was:\n{stdout}"
    );
    fixture.assert_launcher_running();
    let result = read_swap_result(&fixture.install);
    assert_eq!(
        result.outcome,
        SwapOutcome::Applied,
        "the supervisor's result: {result:?}"
    );
    assert_eq!(
        result.version.as_deref(),
        Some(UPDATED_VERSION),
        "the result names the applied release: {result:?}"
    );
    wait_request_removed(&fixture.install);
    assert_eq!(
        fs::read(staged_exe(&fixture.install)).expect("read the staged artifact the app wrote"),
        artifact_bytes,
        "the app staged the 0.2.0 artifact under the canonical name"
    );
    assert_eq!(
        load_sidecar(&staged_sidecar(&fixture.install))
            .expect("read the staged sidecar the app wrote")
            .version,
        UPDATED_VERSION,
        "the app wrote the canonical staged pair for the new release"
    );
    let after_update = fixture.wait_healthy_version(UPDATED_VERSION);
    assert_health(&after_update, UPDATED_VERSION);
    assert_eq!(
        load_sidecar(&baseline_sidecar(&fixture.install))
            .expect("read the committed current sidecar")
            .version,
        UPDATED_VERSION,
        "the committed `current` generation is 0.2.0"
    );
    assert_eq!(
        sha256_file(&baseline_exe(&fixture.install)).expect("hash the committed current binary"),
        sha256_file(&artifact).expect("hash the 0.2.0 artifact"),
        "`current` holds the artifact that was staged"
    );
    assert_eq!(
        load_sidecar(&generation_sidecar(&fixture.install, PREVIOUS_DIR))
            .expect("read the previous sidecar")
            .version,
        BASELINE_VERSION,
        "the generation this update replaced is `previous` and names 0.1.0"
    );
    assert_eq!(
        sha256_file(&generation_exe(&fixture.install, PREVIOUS_DIR))
            .expect("hash the previous binary"),
        baseline_sha,
        "`previous` holds the 0.1.0 bytes"
    );

    // 9. A rollback, end to end. cmd.exe is a real PE binary with a real digest, so the signature and
    //    digest checks pass and the failure is the only thing left: no `/api/health` within the probe
    //    window. The supervisor must answer `rolled_back` (exit 3), keep serving 0.2.0, and leave the
    //    committed generation untouched.
    let broken_artifact = copy_release(&fixture.root, "cmd-0.3.0.exe", &system32("cmd.exe"));
    let broken_bytes = fs::read(&broken_artifact).expect("read the 0.3.0 artifact");
    let broken_manifest =
        signed_manifest(ROLLBACK_VERSION, "stable", &broken_bytes, BASELINE_VERSION);
    let broken_manifest_path = fixture.root.join("releases").join("0.3.0.json");
    write_manifest(&broken_manifest_path, &broken_manifest);

    let output = stage(&fixture.install, &broken_artifact, &broken_manifest_path);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(3),
        "a validly-signed update that cannot serve must exit 3 (rolled_back); stdout was:\n\
         {stdout}\nstderr was:\n{stderr}\n--- launcher stderr ---\n{}",
        fixture.stderr_text()
    );
    assert!(
        stdout.contains(&format!("rolled_back {ROLLBACK_VERSION}")),
        "the stager reports the rollback; stdout was:\n{stdout}"
    );
    fixture.assert_launcher_running();
    let result = read_swap_result(&fixture.install);
    assert_eq!(
        result.outcome,
        SwapOutcome::RolledBack,
        "the supervisor's result: {result:?}"
    );
    assert_eq!(
        result.version.as_deref(),
        Some(ROLLBACK_VERSION),
        "the result names the release that failed: {result:?}"
    );
    assert_eq!(
        result.sha256.as_deref(),
        Some(broken_manifest.sha256.as_str()),
        "the result carries the digest the launcher verified, so the app can remember the \
         artifact without reading a file that may be gone: {result:?}"
    );
    assert!(
        result
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("health")),
        "the rollback says the candidate could not answer health: {result:?}"
    );

    let after_rollback = fixture.wait_healthy_version(UPDATED_VERSION);
    assert_health(&after_rollback, UPDATED_VERSION);
    // I3: the rollback verdict is `rolled back from <the candidate>`, not the refusal's phantom
    // "repaired from baseline".
    let (status, body) = http_get(fixture.port, "/api/state", Some(&fixture.token))
        .expect("query /api/state after the rollback");
    assert_eq!(
        status, 200,
        "the rolled-back device serves its state: {body}"
    );
    let rolled_back = State::parse(&body).expect("the app writes the state document");
    assert_eq!(
        rolled_back.last_verdict.detail,
        format!("rolled back from {ROLLBACK_VERSION}"),
        "the last verdict names the release that failed: {:?}",
        rolled_back.last_verdict
    );
    assert_eq!(
        rolled_back.last_verdict.outcome,
        VerdictOutcome::NeedsAttention,
        "a rollback needs attention; it is not a clean start"
    );
    let remembered = rolled_back
        .rolled_back
        .iter()
        .find(|artifact| artifact.version == ROLLBACK_VERSION)
        .unwrap_or_else(|| {
            panic!(
                "the rollback is remembered by digest: {:?}",
                rolled_back.rolled_back
            )
        });
    assert_eq!(
        remembered.sha256, broken_manifest.sha256,
        "the remembered digest is the artifact the launcher rolled back"
    );
    assert!(
        remembered.at_ms > 0,
        "the remembered rollback names when the supervisor answered: {remembered:?}"
    );
    assert_eq!(
        load_sidecar(&baseline_sidecar(&fixture.install))
            .expect("read the current sidecar after the rollback")
            .version,
        UPDATED_VERSION,
        "the rollback does not promote the previous generation over a working current one"
    );
    assert_eq!(
        fs::read(app_exe(&fixture.install)).expect("read the running app after the rollback"),
        artifact_bytes,
        "the running exe is byte-identical to the 0.2.0 artifact"
    );
    assert_eq!(
        load_sidecar(&generation_sidecar(&fixture.install, PREVIOUS_DIR))
            .expect("read the previous sidecar after the rollback")
            .version,
        BASELINE_VERSION,
        "0.1.0 is still the fallback generation"
    );

    // 10. Stop everything and prove the temp tree is gone. The supervisor owns the app child through
    //    its job, so stopping it is enough; the pid-file kill is the Drop net for a failure path.
    fixture.stop_launcher();
    let root = fixture.root.clone();
    drop(fixture);
    assert!(
        !root.exists(),
        "the temporary install tree survived cleanup: {}",
        root.display()
    );
}

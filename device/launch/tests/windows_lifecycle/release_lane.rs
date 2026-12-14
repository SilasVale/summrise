//! The release lane: a signed release fetched over loopback HTTP, applied, and its refusals.

use super::*;

/// The release lane end to end (design §4.4, §6): `summrise-device --check-update` fetches one
/// signed document and one artifact from a real loopback HTTP server, the running supervisor swaps
/// the pair, and `baseline\current` becomes the release the document names. The same lane must then
/// refuse a genuine canary document on a stable device and a signed downgrade, before either one can
/// stage anything.
///
/// The channel is `stable` throughout. The document is signed with the fixture key, so what is on
/// trial is the downloader's verifier, the digest check, the stager, and the supervisor's swap — no
/// step is short-circuited by a test-side helper. All three phases run against one supervisor, which
/// is what makes "health still 0.4.0" and "`baseline\current` unchanged" statements about the same
/// running device rather than about three fresh ones.
#[test]
fn the_lane_fetches_verifies_and_applies_a_signed_release() {
    require_fixture_key();

    let mut fixture = Fixture::new("release-lane");
    fixture.prepare_baseline();
    fixture.start_launcher();
    fixture.wait_healthy_version(BASELINE_VERSION);

    // 1. A signed 0.4.0 release applies end to end. The artifact is this build's own device binary:
    //    the release version is a signed fact from the document and the sidecar, not a property of
    //    the executable's bytes (F6), so the lane can prove the whole path without a second build.
    let artifact = fs::read(device_exe()).expect("read the device binary as the release artifact");
    let artifact_sha = sha256_bytes(&artifact);
    let server = ReleaseServer::start(|base| {
        let document = signed_release(
            RELEASE_VERSION,
            "stable",
            &format!("{base}/artifact.exe"),
            &artifact,
            BASELINE_VERSION,
        );
        vec![
            ReleaseRoute {
                path: "/release.json",
                content_type: "application/json",
                body: serde_json::to_vec(&document).expect("the release document serializes"),
            },
            ReleaseRoute {
                path: "/artifact.exe",
                content_type: "application/octet-stream",
                body: artifact.clone(),
            },
        ]
    });

    let output = check_update(
        &fixture.install,
        &fixture.data,
        &server.url("/release.json"),
        "stable",
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "the real --check-update must fetch, verify and stage {RELEASE_VERSION}, and the running \
         supervisor must apply it; stdout was:\n{stdout}\nstderr was:\n{stderr}\n\
         --- launcher stderr ---\n{}",
        fixture.stderr_text()
    );
    assert!(
        stdout.contains(&format!("applied {RELEASE_VERSION}")),
        "the mode reports the supervisor's outcome; stdout was:\n{stdout}"
    );
    fixture.assert_launcher_running();
    let result = read_swap_result(&fixture.install);
    assert_eq!(
        result.outcome,
        SwapOutcome::Applied,
        "the supervisor's result for the fetched release: {result:?}"
    );
    assert_eq!(
        result.version.as_deref(),
        Some(RELEASE_VERSION),
        "the result names the release the document signed: {result:?}"
    );
    wait_request_removed(&fixture.install);
    assert_eq!(
        fs::read(staged_exe(&fixture.install))
            .expect("read the staged artifact the downloader wrote"),
        artifact,
        "the bytes the lane downloaded are the bytes the stager committed"
    );
    let health = fixture.wait_healthy_version(RELEASE_VERSION);
    assert_health(&health, RELEASE_VERSION);
    assert_eq!(
        load_sidecar(&baseline_sidecar(&fixture.install))
            .expect("read baseline\\current\\baseline.json")
            .version,
        RELEASE_VERSION,
        "baseline\\current\\baseline.json names the release the lane applied"
    );
    assert_eq!(
        sha256_file(&baseline_exe(&fixture.install)).expect("hash baseline\\current"),
        artifact_sha,
        "`current` holds the artifact whose digest the document signed"
    );
    assert_eq!(
        load_sidecar(&generation_sidecar(&fixture.install, PREVIOUS_DIR))
            .expect("read the previous sidecar")
            .version,
        BASELINE_VERSION,
        "the generation the lane replaced is `previous` and names {BASELINE_VERSION}"
    );
    drop(server);

    // What "nothing changes" will be measured against: the committed generation and the last
    // supervisor answer, both from the 0.4.0 apply above.
    let current_sidecar = fs::read(baseline_sidecar(&fixture.install))
        .expect("read baseline\\current\\baseline.json");
    let current_sha = sha256_file(&baseline_exe(&fixture.install)).expect("hash baseline\\current");
    let last_result =
        fs::read(swap_result(&fixture.install)).expect("read the applied swap result");

    // 2. A signed 0.5.0 canary document is genuine, but it is not this stable device's release.
    //    The policy answer comes before the artifact request, so there is no swap request and no
    //    supervisor answer: exit 4, a message that names the channel, and the last applied result
    //    (not a refusal result) is still on disk. The `/artifact.exe` route is deliberately absent:
    //    a downloader that fetched it would answer 404 and exit 1, which this assertion would see.
    let server = ReleaseServer::start(|base| {
        let document = signed_release(
            CANARY_VERSION,
            "canary",
            &format!("{base}/artifact.exe"),
            &artifact,
            BASELINE_VERSION,
        );
        vec![ReleaseRoute {
            path: "/release.json",
            content_type: "application/json",
            body: serde_json::to_vec(&document).expect("the release document serializes"),
        }]
    });
    let output = check_update(
        &fixture.install,
        &fixture.data,
        &server.url("/release.json"),
        "stable",
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(4),
        "a canary document on a stable device is a refusal (4), not a failed attempt (1); \
         stdout was:\n{stdout}\nstderr was:\n{stderr}\n--- launcher stderr ---\n{}",
        fixture.stderr_text()
    );
    assert!(
        stderr.contains("does not accept the release's channel"),
        "the refusal must name the channel, not a transport or staging failure; stderr was:\n{stderr}"
    );
    assert_eq!(
        read_swap_result(&fixture.install).outcome,
        SwapOutcome::Applied,
        "a document refused before staging asks the supervisor nothing, so the last answer is still \
         the 0.4.0 apply"
    );
    assert_eq!(
        fs::read(swap_result(&fixture.install)).expect("read the swap result after the refusal"),
        last_result,
        "a pre-stage refusal must not replace the supervisor's last answer"
    );
    assert!(
        !swap_request(&fixture.install).exists(),
        "a refused document must not leave a swap request behind"
    );
    fixture.assert_launcher_running();
    fixture.wait_healthy_version(RELEASE_VERSION);
    assert_eq!(
        fs::read(baseline_sidecar(&fixture.install))
            .expect("read baseline\\current\\baseline.json after the refusal"),
        current_sidecar,
        "a refused canary release leaves baseline\\current\\baseline.json untouched"
    );
    assert_eq!(
        sha256_file(&baseline_exe(&fixture.install))
            .expect("hash baseline\\current after the refusal"),
        current_sha,
        "a refused canary release leaves the current generation untouched"
    );
    drop(server);

    // The state document is what the version policy compares against. It must name the release the
    // supervisor booted, or the downgrade below would be measured against the wrong fact.
    let (status, body) =
        http_get(fixture.port, "/api/state", Some(&fixture.token)).expect("query /api/state");
    assert_eq!(status, 200, "the running app answers /api/state: {body}");
    let state = State::parse(&body).expect("the app writes the state document");
    assert_eq!(
        state.install.version, RELEASE_VERSION,
        "the state document names {RELEASE_VERSION}, so the next document is a downgrade"
    );

    // 3. A signed, stable 0.3.0 document is a downgrade while the state names 0.4.0. The version
    //    policy must refuse it before the artifact is fetched; nothing may change.
    let server = ReleaseServer::start(|base| {
        let document = signed_release(
            DOWNGRADE_VERSION,
            "stable",
            &format!("{base}/artifact.exe"),
            &artifact,
            BASELINE_VERSION,
        );
        vec![ReleaseRoute {
            path: "/release.json",
            content_type: "application/json",
            body: serde_json::to_vec(&document).expect("the release document serializes"),
        }]
    });
    let output = check_update(
        &fixture.install,
        &fixture.data,
        &server.url("/release.json"),
        "stable",
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(4),
        "a signed downgrade from {RELEASE_VERSION} to {DOWNGRADE_VERSION} is a refusal (4); \
         stdout was:\n{stdout}\nstderr was:\n{stderr}\n--- launcher stderr ---\n{}",
        fixture.stderr_text()
    );
    assert!(
        stderr.contains("not newer than the installed version"),
        "the refusal must name the version rule, not a transport or staging failure; stderr \
         was:\n{stderr}"
    );
    assert!(
        !swap_request(&fixture.install).exists(),
        "a downgrade must not leave a swap request behind"
    );
    fixture.assert_launcher_running();
    fixture.wait_healthy_version(RELEASE_VERSION);
    assert_eq!(
        fs::read(baseline_sidecar(&fixture.install))
            .expect("read baseline\\current\\baseline.json after the downgrade"),
        current_sidecar,
        "a refused downgrade leaves baseline\\current\\baseline.json untouched"
    );
    assert_eq!(
        sha256_file(&baseline_exe(&fixture.install))
            .expect("hash baseline\\current after the downgrade"),
        current_sha,
        "a refused downgrade leaves the current generation untouched"
    );
    assert_eq!(
        fs::read(swap_result(&fixture.install)).expect("read the swap result after the downgrade"),
        last_result,
        "a refused downgrade must not replace the supervisor's last answer"
    );
    drop(server);

    fixture.stop_launcher();
    let root = fixture.root.clone();
    drop(fixture);
    assert!(
        !root.exists(),
        "the temporary install tree survived cleanup: {}",
        root.display()
    );
}

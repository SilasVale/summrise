//! The swap protocol's tests: the request, the result and its reason kinds.

use super::*;

#[test]
fn a_legacy_install_still_writes_the_swap_request() {
    let dir = TempDir::new("handoff-legacy");
    let install = dir.join("install");
    let key = signing_key();
    let bytes = b"the release bytes";
    let manifest = manifest_for("2.0.3", "stable", bytes, &key, "2.0.0");
    let released =
        stage(bytes, &manifest, &key.verifying_key(), &install).expect("a legacy install stages");

    let launcher = RecordingLauncher::default();
    let handoff = hand_off_with(&install, &released, &HandoffOptions::restart(), &launcher)
        .expect("a legacy stage still asks the supervisor");

    let Handoff::Swap { requested_at_ms } = handoff else {
        panic!("a legacy install has no launcher mode: {handoff:?}");
    };
    assert!(
        launcher.calls.borrow().is_empty(),
        "a legacy install never runs the version launcher"
    );
    assert!(
        !install.join(VERSIONS_DIR).exists(),
        "a legacy install writes no versions/ directory"
    );
    let request = fs::read(swap_request_path(&install)).expect("the request is readable");
    match parse_swap_request(&request, requested_at_ms) {
        SwapRequestState::Valid(request) => {
            assert_eq!(request.version, "2.0.3");
            assert_eq!(request.sha256, released.sha256);
        }
        other => panic!("the launcher must parse what the stager wrote: {other:?}"),
    }
}

#[test]
fn a_request_is_what_the_launcher_parses_and_a_stale_result_is_removed() {
    let dir = TempDir::new("request-wire");
    let install = dir.join("install");
    fs::create_dir_all(&install).expect("the install directory is creatable");
    fs::write(
        swap_result_path(&install),
        br#"{"outcome":"applied","version":"1.0.0","at_ms":100}"#,
    )
    .expect("the stale result is writable");
    let sha256 = "ab".repeat(32);
    let release = StagedRelease::pair(&install, "2.0.3", sha256);

    let requested_at_ms =
        request_swap(&install, &release).expect("the request is written atomically");

    assert!(
        requested_at_ms > 100,
        "the fixture result predates this request"
    );
    assert!(
        !swap_result_path(&install).exists(),
        "a result written before the request must not be read as this swap's answer"
    );
    let bytes = fs::read(swap_request_path(&install)).expect("the request is readable");
    match parse_swap_request(&bytes, requested_at_ms) {
        SwapRequestState::Valid(request) => {
            assert_eq!(request.requested_at_ms, requested_at_ms);
            assert_eq!(request.version, "2.0.3");
            assert_eq!(request.sha256, release.sha256);
        }
        other => panic!("the launcher must parse what the app wrote: {other:?}"),
    }
    let document: serde_json::Value = serde_json::from_slice(&bytes).expect("the request is JSON");
    let mut keys: Vec<&str> = document
        .as_object()
        .expect("the request is an object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["requested_at_ms", "sha256", "version"]);
}

#[test]
fn a_result_is_the_supervisors_contract_and_its_exit_code() {
    let dir = TempDir::new("result-wire");
    let install = dir.join("install");
    fs::create_dir_all(&install).expect("the install directory is creatable");
    let sha256 = "ab".repeat(32);
    let cases = [
        (
            format!(r#"{{"outcome":"applied","version":"2.0.3","sha256":"{sha256}","at_ms":200}}"#),
            SwapOutcome::Applied,
            Some("2.0.3"),
            Some(sha256.as_str()),
            0,
        ),
        (
            format!(
                r#"{{"outcome":"rolled_back","version":"2.0.3","sha256":"{sha256}","at_ms":200,"reason":"no health"}}"#
            ),
            SwapOutcome::RolledBack,
            Some("2.0.3"),
            Some(sha256.as_str()),
            3,
        ),
        (
            r#"{"outcome":"refused","at_ms":200,"reason":"bad signature"}"#.to_owned(),
            SwapOutcome::Refused,
            None,
            None,
            4,
        ),
        (
            format!(
                r#"{{"outcome":"refused","sha256":"{sha256}","at_ms":200,"reason":"the request named another version"}}"#
            ),
            SwapOutcome::Refused,
            None,
            Some(sha256.as_str()),
            4,
        ),
    ];

    for (document, outcome, version, sha, code) in cases {
        fs::write(swap_result_path(&install), &document).expect("the result is writable");
        let result = await_swap_result(&install, 100, Duration::from_millis(50))
            .expect("the result is this request's answer");

        assert_eq!(result.outcome, outcome, "{document}");
        assert_eq!(result.version.as_deref(), version, "{document}");
        assert_eq!(result.sha256.as_deref(), sha, "{document}");
        assert_eq!(result.outcome.exit_code(), code, "{document}");
    }

    for document in [
        r#"{"outcome":"applied","version":"2.0.3","at_ms":200,"extra":true}"#,
        r#"{"outcome":"applied","version":"2.0.3"}"#,
        r#"{"outcome":"unknown","at_ms":200}"#,
    ] {
        assert!(
            serde_json::from_str::<SwapResult>(document).is_err(),
            "a result the launcher never writes must not parse: {document}"
        );
    }
}

#[test]
fn reason_kind_maps_unknown_and_legacy_codes_to_unspecified() {
    // Every spelling this build knows still round-trips, so the closed set is unchanged.
    for kind in ReasonKind::ALL {
        let document = format!("\"{}\"", kind.as_str());
        assert_eq!(
            serde_json::from_str::<ReasonKind>(&document).expect("a known code parses"),
            kind,
            "{document}"
        );
    }
    // A future launcher's code, an empty string and an old free-text value are all tolerated:
    // they collapse to the one in-set value rather than failing the whole result parse.
    for document in [
        r#""a_future_launcher_code""#,
        r#""""#,
        r#""signature verification failed""#,
    ] {
        assert_eq!(
            serde_json::from_str::<ReasonKind>(document).expect("an unknown code still parses"),
            ReasonKind::Unspecified,
            "{document}"
        );
    }
    // Absent stays absent at the field level (the `#[serde(default)]` on the reader), so an
    // older result without `reason_kind` is unaffected by this boundary change.
    let absent = r#"{"outcome":"applied","at_ms":200}"#;
    assert!(serde_json::from_str::<SwapResult>(absent).is_ok());
}

#[test]
fn a_launcher_result_with_reason_kind_is_awaited_without_the_full_timeout() {
    // The launcher writes pretty JSON with `reason_kind` beside the other fields. The strict
    // reader used to treat that new field as a leftover, so `await_swap_result` polled until
    // its 60 s deadline instead of returning the answer that was already on disk.
    let dir = TempDir::new("result-launcher-reason-kind");
    let install = dir.join("install");
    fs::create_dir_all(&install).expect("the install directory is creatable");
    fs::write(
        swap_result_path(&install),
        br#"{
  "outcome": "applied",
  "version": "0.4.0",
  "sha256": "abababab",
  "at_ms": 200,
  "reason_kind": "none"
}"#,
    )
    .expect("the result is writable");

    let result = await_swap_result(&install, 100, Duration::from_millis(500))
        .expect("a launcher-written result must parse as this request's answer");
    assert_eq!(result.outcome, SwapOutcome::Applied);
    assert_eq!(result.version.as_deref(), Some("0.4.0"));
    assert_eq!(result.reason_kind, Some(ReasonKind::None));
}

#[test]
fn a_legacy_result_without_reason_kind_still_awaits() {
    // An older launcher never wrote the field; the reader must stay backward compatible.
    let dir = TempDir::new("result-legacy-no-reason-kind");
    let install = dir.join("install");
    fs::create_dir_all(&install).expect("the install directory is creatable");
    fs::write(
        swap_result_path(&install),
        br#"{"outcome":"applied","version":"1.0.0","at_ms":200}"#,
    )
    .expect("the result is writable");

    let result = await_swap_result(&install, 100, Duration::from_millis(500))
        .expect("an older result without reason_kind must still parse");
    assert_eq!(result.outcome, SwapOutcome::Applied);
    assert_eq!(result.version.as_deref(), Some("1.0.0"));
    assert_eq!(
        result.reason_kind, None,
        "an older result has no classifier"
    );
}

#[test]
fn an_unknown_reason_kind_does_not_fail_the_whole_result() {
    // A future launcher's code must collapse to `Unspecified` inside the closed enum (already
    // covered at the enum level), and must not reject the surrounding result any more.
    let document = r#"{"outcome":"applied","version":"0.4.0","at_ms":200,"reason_kind":"a_future_launcher_code"}"#;
    let result: SwapResult =
        serde_json::from_str(document).expect("a future reason code must not fail the result");
    assert_eq!(result.outcome, SwapOutcome::Applied);
    assert_eq!(result.version.as_deref(), Some("0.4.0"));
    assert_eq!(
        result.reason_kind,
        Some(ReasonKind::Unspecified),
        "a code this build does not know stays inside the closed set"
    );
}

#[test]
fn launcher_written_result_is_read_by_the_device_waiter() {
    // No hand-copied JSON: use the launcher's own constructor and writer exactly as the
    // supervisor does, then read it back with the device's CLI waiter.
    let dir = TempDir::new("result-roundtrip");
    let install = dir.join("install");
    fs::create_dir_all(&install).expect("the install directory is creatable");
    let sha256 = "cd".repeat(32);
    let written = summrise_launch::SwapResult::applied("0.4.0", sha256.clone(), 200);
    summrise_launch::write_swap_result(&swap_result_path(&install), &written)
        .expect("the launcher writes the result");
    let bytes = fs::read(swap_result_path(&install)).expect("the result is readable");
    assert!(
        std::str::from_utf8(&bytes)
            .expect("the result is UTF-8")
            .contains("reason_kind"),
        "the launcher really writes reason_kind, so the device reader must accept it"
    );

    let result = await_swap_result(&install, 100, Duration::from_millis(500))
        .expect("the device waiter must accept the launcher's result without timing out");
    assert_eq!(result.outcome, SwapOutcome::Applied);
    assert_eq!(result.version.as_deref(), Some("0.4.0"));
    assert_eq!(result.sha256.as_deref(), Some(sha256.as_str()));
    assert_eq!(result.reason_kind, Some(ReasonKind::None));
}

#[test]
fn waiting_ignores_a_result_older_than_the_request() {
    let dir = TempDir::new("result-stale");
    let install = dir.join("install");
    fs::create_dir_all(&install).expect("the install directory is creatable");
    fs::write(
        swap_result_path(&install),
        br#"{"outcome":"applied","version":"1.0.0","at_ms":50}"#,
    )
    .expect("the stale result is writable");

    let result = await_swap_result(&install, 100, Duration::from_millis(250));

    assert!(
        matches!(result, Err(StageError::NoResult(_))),
        "a result from before the request is not an answer: {result:?}"
    );
    assert!(
        !swap_result_path(&install).exists(),
        "the stale result is discarded while waiting"
    );
}

#[test]
fn an_unanswered_request_times_out_instead_of_waiting_forever() {
    let dir = TempDir::new("result-timeout");
    let install = dir.join("install");
    fs::create_dir_all(&install).expect("the install directory is creatable");

    let result = await_swap_result(&install, 100, Duration::from_millis(50));

    assert!(
        matches!(result, Err(StageError::NoResult(ref detail)) if detail.contains("50 ms")),
        "{result:?}"
    );
}

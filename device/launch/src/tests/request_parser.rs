use super::*;

fn request_bytes(at_ms: u64, version: &str, sha256: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "requested_at_ms": at_ms,
        "version": version,
        "sha256": sha256,
    }))
    .unwrap()
}

#[test]
fn a_fresh_request_parses() {
    let sha = sha256_bytes(b"new release");
    let bytes = request_bytes(1_000_000, "2.0.4", &sha);
    match parse_swap_request(&bytes, 1_000_500) {
        SwapRequestState::Valid(request) => {
            assert_eq!(request.version, "2.0.4");
            assert_eq!(request.sha256, sha);
        }
        other => panic!("expected Valid, got {other:?}"),
    }
}

#[test]
fn a_request_at_the_ten_minute_boundary_is_still_valid() {
    let sha = sha256_bytes(b"new release");
    let bytes = request_bytes(1_000_000, "2.0.4", &sha);
    assert!(matches!(
        parse_swap_request(&bytes, 1_000_000 + SWAP_REQUEST_TIMEOUT_MS),
        SwapRequestState::Valid(_)
    ));
}

#[test]
fn an_old_request_is_refused_and_never_retried() {
    let sha = sha256_bytes(b"new release");
    let bytes = request_bytes(1_000_000, "2.0.4", &sha);
    match parse_swap_request(&bytes, 1_000_000 + SWAP_REQUEST_TIMEOUT_MS + 1) {
        SwapRequestState::TooOld { request, age_ms } => {
            assert_eq!(request.version, "2.0.4");
            assert_eq!(age_ms, SWAP_REQUEST_TIMEOUT_MS + 1);
        }
        other => panic!("expected TooOld, got {other:?}"),
    }
}

#[test]
fn a_garbage_request_is_refused() {
    assert!(matches!(
        parse_swap_request(b"", 1_000_000),
        SwapRequestState::Invalid(_)
    ));
    assert!(matches!(
        parse_swap_request(b"{not json", 1_000_000),
        SwapRequestState::Invalid(_)
    ));
    // Unknown fields are not silently ignored: the request is a contract, not a bag.
    let unknown = br#"{"requested_at_ms":5,"version":"2.0.4","sha256":"0000000000000000000000000000000000000000000000000000000000000000","extra":1}"#;
    assert!(matches!(
        parse_swap_request(unknown, 1_000_000),
        SwapRequestState::Invalid(_)
    ));
    // A version that would make the signed message ambiguous is not a request.
    let newline = serde_json::to_vec(&json!({
        "requested_at_ms": 5,
        "version": "2.0.4\nx",
        "sha256": sha256_bytes(b"x"),
    }))
    .unwrap();
    assert!(matches!(
        parse_swap_request(&newline, 1_000_000),
        SwapRequestState::Invalid(_)
    ));
    // Nor is a malformed digest.
    let bad_sha = request_bytes(5, "2.0.4", "not-a-digest");
    assert!(matches!(
        parse_swap_request(&bad_sha, 1_000_000),
        SwapRequestState::Invalid(_)
    ));
}

#[test]
fn a_missing_request_file_is_missing_not_malformed() {
    let tmp = TempDir::new("request-missing");
    assert_eq!(
        read_swap_request(&tmp.path().join("swap.request.json"), 1_000_000),
        SwapRequestState::Missing
    );
}

#[test]
fn the_result_json_is_the_documented_contract() {
    let sha256 = "ab".repeat(32);
    let applied = serde_json::to_string(&SwapResult::applied("2.0.4", &sha256, 42)).unwrap();
    assert_eq!(
        applied,
        format!(
            r#"{{"outcome":"applied","version":"2.0.4","sha256":"{sha256}","at_ms":42,"reason_kind":"none"}}"#
        )
    );

    let rolled_back = serde_json::to_string(&SwapResult::rolled_back(
        "2.0.4",
        &sha256,
        43,
        "health failed",
    ))
    .unwrap();
    assert_eq!(
        rolled_back,
        format!(
            r#"{{"outcome":"rolled_back","version":"2.0.4","sha256":"{sha256}","at_ms":43,"reason":"health failed","reason_kind":"rollback"}}"#
        )
    );

    let refused = serde_json::to_string(&SwapResult::refused(44, "request was old")).unwrap();
    assert_eq!(
        refused,
        r#"{"outcome":"refused","at_ms":44,"reason":"request was old","reason_kind":"unspecified"}"#,
        "a request that never reached a verified pair has no digest to name"
    );

    let refused_verified = serde_json::to_string(&SwapResult::refused_verified(
        &sha256,
        45,
        "the request named another version",
    ))
    .unwrap();
    assert_eq!(
        refused_verified,
        format!(
            r#"{{"outcome":"refused","sha256":"{sha256}","at_ms":45,"reason":"the request named another version","reason_kind":"unspecified"}}"#
        ),
        "a refusal after verification names the artifact it did not install"
    );
}

#[test]
fn a_result_round_trips_through_its_file() {
    let tmp = TempDir::new("result-file");
    let path = tmp.path().join("swap.result.json");
    let result = SwapResult::applied("2.0.4", "cd".repeat(32), 42);
    write_swap_result(&path, &result).expect("write");
    let parsed: SwapResult = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(parsed, result);
}

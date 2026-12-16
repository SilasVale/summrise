//! how runs and calls are audited.

use crate::common::{
    audit_lines, denial_lines, get, hex, http_status, open_channel, post_json, seed_audit_file,
    send, signing_key, Fixture, TestServer, OPERATOR_TOKEN, START_MS,
};
use axum::http::StatusCode;
use serde_json::json;
use serde_json::Value;

#[tokio::test]
async fn a_bad_operator_token_is_a_denial_line_not_an_audit_line() {
    let fixture = Fixture::new("denial-bad-operator-token");

    let (status, _) = send(
        fixture.app(),
        post_json("/auth", json!({ "token": "00".repeat(32) })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let denied = denial_lines(&fixture).pop().expect("the denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(401));
    assert_eq!(denied["detail"], json!("bad_operator_token"));
    assert!(
        denied.get("device_id").is_none(),
        "a token refusal names no device: {denied}"
    );
    assert!(
        audit_lines(&fixture).is_empty(),
        "an unauthenticated refusal never reaches the authenticated audit"
    );
}

#[tokio::test]
async fn a_channel_with_a_bad_device_token_is_a_denial_line() {
    let fixture = Fixture::new("denial-bad-device-token");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token) = fixture.register(&signing_key(0xa6)).await;

    let error = open_channel(&server, &device_id, &"cd".repeat(32))
        .await
        .expect_err("a wrong device token is refused");
    assert_eq!(http_status(&error), Some(401));

    let denied = denial_lines(&fixture).pop().expect("the denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(401));
    assert_eq!(denied["detail"], json!("bad_device_token"));
    assert_eq!(denied["device_id"], json!(device_id));
    assert_eq!(
        audit_lines(&fixture).len(),
        2,
        "the sign-in and the seeded registration are the only audit lines"
    );
}

#[tokio::test]
async fn the_audit_cap_prunes_the_oldest_lines_and_keeps_the_newest() {
    const CAP: u64 = 200;
    let fixture = Fixture::with_audit_cap("audit-retention", CAP);
    for _ in 0..40 {
        let (status, _) = send(
            fixture.app(),
            post_json("/auth", json!({ "token": hex(&OPERATOR_TOKEN) })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }
    // Forty sign-ins overflow the session table; read the audit with a fresh session.
    let session = fixture.authenticate().await;

    let record = summrise_record::Record::open_file(fixture.config.data.join("audit.db"), u64::MAX)
        .expect("the audit record opens");
    assert!(
        record.last_seq() >= 40,
        "every action was recorded: {}",
        record.last_seq()
    );
    assert!(
        record.oldest_seq() > 1,
        "the cap pruned the oldest lines: {}",
        record.oldest_seq()
    );
    assert!(
        !fixture.config.data.join("audit.1.jsonl").exists(),
        "a record has no rotated generation"
    );

    let (status, body) = send(fixture.app(), get("/audit?limit=1000", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    let lines = body.as_array().expect("a list of audit lines");
    assert!(!lines.is_empty());
    assert!(
        lines.len() < 40,
        "the pruned lines are not accumulated: {} lines",
        lines.len()
    );
    let newest = record.newest(1).expect("the newest row");
    let newest: Value = serde_json::from_str(&newest[0].json).expect("the newest row is JSON");
    assert_eq!(
        lines[0]["ts_ms"], newest["ts_ms"],
        "the answer starts at the record's newest row"
    );
    assert_eq!(lines[0]["kind"], newest["kind"]);
}

// ---- the audit source -------------------------------------------------------------------------

/// `/audit/source` names the file it reads, its size and the moments of its first and last lines,
/// and the retention rule as the fixture configured it. With no `audit.1.jsonl`, the rotated
/// predecessor is omitted: a page must not draw an older generation the disk does not have.
#[tokio::test]
async fn the_audit_source_reports_the_record_and_omits_a_rotation() {
    const CAP: u64 = 4096;
    let fixture = Fixture::with_audit_cap("audit-source-current", CAP);
    let session = fixture.authenticate().await;
    let lines = vec![
        json!({ "ts_ms": START_MS + 1_000, "kind": "auth", "status": 200 }),
        json!({ "ts_ms": START_MS + 2_000, "kind": "auth", "status": 200 }),
    ];
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let (status, body) = send(fixture.app(), get("/audit/source", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the source read: {body}");
    assert_eq!(body["file"], json!("audit.db"));
    assert!(
        body["bytes"].as_u64().is_some_and(|bytes| bytes > 0),
        "the record has a size: {body}"
    );
    assert_eq!(body["oldest_ts_ms"], json!(START_MS + 1_000));
    assert_eq!(body["newest_ts_ms"], json!(START_MS + 2_000));
    assert_eq!(
        body["max_bytes"],
        json!(CAP),
        "the cap is the fixture's configured one, not the 8 MiB default: {body}"
    );
    assert_eq!(
        body["rotations"],
        json!(0),
        "a record has no generations: {body}"
    );
    assert!(
        body.get("rotated").is_none(),
        "no predecessor exists, so the answer must omit it: {body}"
    );
}

/// The size `/audit/source` reports is the quantity the cap governs: the retained rows' JSON
/// bytes, never the SQLite file's page overhead. The budget is a row budget, so a file whose pages
/// push it past `max_bytes` while its rows fit must not read as an over-cap audit.
#[tokio::test]
async fn the_audit_source_size_is_within_its_cap() {
    const CAP: u64 = 2_048;
    let fixture = Fixture::with_audit_cap("audit-source-cap", CAP);
    for _ in 0..40 {
        let (status, _) = send(
            fixture.app(),
            post_json("/auth", json!({ "token": hex(&OPERATOR_TOKEN) })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }
    // Forty sign-ins overflow the session table; read the source with a fresh session.
    let session = fixture.authenticate().await;

    let file_bytes = std::fs::metadata(fixture.config.data.join("audit.db"))
        .expect("the record exists")
        .len();
    assert!(
        file_bytes > CAP,
        "the fixture overflows the cap in pages: {file_bytes} > {CAP}"
    );

    let (status, body) = send(fixture.app(), get("/audit/source", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the source read: {body}");
    assert_eq!(body["max_bytes"], json!(CAP));
    let bytes = body["bytes"].as_u64().expect("the answer has a size");
    assert!(bytes > 0, "a record with rows has a size: {body}");
    assert!(
        bytes <= CAP,
        "the reported size is the capped rows, not the file's pages: {body}"
    );

    let record = summrise_record::Record::open_file(fixture.config.data.join("audit.db"), u64::MAX)
        .expect("the audit record opens");
    assert!(
        record.last_seq() >= 40,
        "the sequence is monotonic: {}",
        record.last_seq()
    );
    assert!(
        record.oldest_seq() > 1,
        "the oldest rows were pruned, not the newest: {}",
        record.oldest_seq()
    );
    assert!(
        !record.newest(1).expect("the newest row reads").is_empty(),
        "the newest row is still readable"
    );
}

/// The record's span is its own oldest and newest row, not a generation's: the page states one
/// history, and there is no older file to name.
#[tokio::test]
async fn the_audit_source_reports_the_records_span() {
    let fixture = Fixture::new("audit-source-span");
    let session = fixture.authenticate().await;
    seed_audit_file(
        &fixture,
        "audit.1.jsonl",
        &[
            json!({ "ts_ms": START_MS - 5_000, "kind": "auth", "status": 200 }),
            json!({ "ts_ms": START_MS - 4_000, "kind": "auth", "status": 200 }),
        ],
    );
    seed_audit_file(
        &fixture,
        "audit.jsonl",
        &[json!({ "ts_ms": START_MS + 1_000, "kind": "auth", "status": 200 })],
    );

    let (status, body) = send(fixture.app(), get("/audit/source", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the source read: {body}");
    assert_eq!(
        body["oldest_ts_ms"],
        json!(START_MS - 5_000),
        "the record's oldest row, across both old names: {body}"
    );
    assert_eq!(body["newest_ts_ms"], json!(START_MS + 1_000));
    assert!(body.get("rotated").is_none(), "there is one record: {body}");
}

/// A record with rows reports its file; there is no "unreadable generation" to omit, because the
/// record is opened once and its facts come from the handle.
#[tokio::test]
async fn the_audit_source_reports_the_record_it_reads() {
    let fixture = Fixture::new("audit-source-fresh");
    let _session = fixture.authenticate().await;

    let (status, body) = send(fixture.app(), get("/audit/source", Some(&_session))).await;
    assert_eq!(status, StatusCode::OK, "the source read: {body}");
    assert_eq!(body["file"], json!("audit.db"));
    assert_eq!(
        body["max_bytes"],
        json!(8 * 1024 * 1024),
        "the retention rule is configured, not read from the record: {body}"
    );
    assert_eq!(body["rotations"], json!(0));
}

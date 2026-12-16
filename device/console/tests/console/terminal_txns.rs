//! the journal exchange's transaction fallback: untagged first, tagged only on `txn_required`.
//!
//! The terminal/session transaction tests retired with the console terminal stream and MCP doors
//! (S5 P3); the journal fallback they shared stays here because `/journal/read` and `/audit/join`
//! remain console routes (S4b).

use crate::common::{
    answer_begin, answer_refused, answer_tool, expect_begin, expect_call, frame_txn, get,
    journal_read_answer, next_json_raw, present_device, send, signing_key, Fixture, TestServer,
};
use axum::http::StatusCode;
use serde_json::json;
use std::time::Duration;

#[tokio::test]
async fn the_journal_reads_are_untagged_and_cache_no_device_transaction() {
    let fixture = Fixture::new("txn-journal-untagged");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xa7)).await;
    let session = fixture.authenticate().await;

    let device_side = async {
        let join = expect_call(&mut device, "journal.get").await;
        assert_eq!(frame_txn(&join), None, "the join is untagged: {join}");
        answer_tool(
            &mut device,
            &join,
            json!({
                "traces": ["a"],
                "missing": [],
                "journal": true,
                "bounded": false,
                "oldest_seq": 1,
                "last_seq": 2,
            }),
        )
        .await;

        let read = expect_call(&mut device, "journal.read").await;
        assert_eq!(
            frame_txn(&read),
            None,
            "the next read neither carries nor opens a cached transaction: {read}"
        );
        answer_tool(
            &mut device,
            &read,
            json!({
                "journal": true,
                "oldest_seq": 1,
                "last_seq": 2,
                "rows": [],
                "more": false,
            }),
        )
        .await;
        assert!(
            tokio::time::timeout(Duration::from_millis(100), next_json_raw(&mut device))
                .await
                .is_err(),
            "the reads leave no transaction begin or commit behind"
        );
    };

    let page = async {
        let (status, body) = send(
            fixture.app(),
            get(
                &format!("/audit/join?device={device_id}&traces=a"),
                Some(&session),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "join: {body}");
        assert_eq!(body["joined"], json!(["a"]), "{body}");

        let (status, body) = send(
            fixture.app(),
            get(&format!("/journal/read?device={device_id}"), Some(&session)),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "window: {body}");
        assert_eq!(body["journal"], json!(true), "{body}");
    };

    tokio::join!(page, device_side);
}

#[tokio::test]
async fn an_old_device_journal_read_falls_back_to_a_tagged_retry() {
    let fixture = Fixture::new("txn-journal-old-device");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xa8)).await;
    let session = fixture.authenticate().await;

    let device_side = async {
        let untagged = expect_call(&mut device, "journal.read").await;
        assert_eq!(frame_txn(&untagged), None, "probe first: {untagged}");
        answer_refused(
            &mut device,
            &untagged,
            "journal.read: txn_required: this call needs a working transaction",
        )
        .await;

        let (begin, _purpose) = expect_begin(&mut device).await;
        answer_begin(&mut device, &begin, "txn-old-device").await;
        let tagged = expect_call(&mut device, "journal.read").await;
        assert_eq!(
            frame_txn(&tagged),
            Some("txn-old-device"),
            "only txn_required activates the old-device fallback: {tagged}"
        );
        answer_tool(
            &mut device,
            &tagged,
            journal_read_answer(1, 2, json!([]), false),
        )
        .await;
    };

    let page = send(
        fixture.app(),
        get(&format!("/journal/read?device={device_id}"), Some(&session)),
    );
    let ((status, body), ()) = tokio::join!(page, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["journal"], json!(true), "{body}");
}

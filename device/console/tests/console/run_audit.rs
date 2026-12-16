//! how unauthenticated refusals are logged apart from the authenticated audit.

use crate::common::{
    audit_lines, denial_lines, http_status, open_channel, post_json, send, signing_key, Fixture,
    TestServer,
};
use axum::http::StatusCode;
use serde_json::json;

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

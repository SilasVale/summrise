//! how anonymous refusals are logged apart from the operator audit.

use crate::common::{
    audit_lines, denial_lines, get, http_status, open_channel, send, signing_key, Fixture,
    TestServer,
};
use axum::http::StatusCode;
use serde_json::json;

/// C5c-5: there is no console sign-in to refuse with a bad operator token; the surviving
/// anonymous refusal is a read of the installer rows. It is a denial line, never
/// an audit line.
#[tokio::test]
async fn an_anonymous_operator_route_refusal_is_a_denial_line_not_an_audit_line() {
    let fixture = Fixture::new("denial-anonymous-operator-route");

    let (status, _) = send(fixture.app(), get("/installer")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let denied = denial_lines(&fixture).pop().expect("the denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(401));
    assert_eq!(denied["detail"], json!("unauthorized"));
    assert!(
        denied.get("device_id").is_none(),
        "an installer refusal names no device: {denied}"
    );
    assert!(
        audit_lines(&fixture).is_empty(),
        "an anonymous refusal never reaches the operator audit"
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
        1,
        "the seeded registration is the only audit line: the console keeps no sign-in"
    );
}

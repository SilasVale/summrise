//! how anonymous refusals are logged apart from the operator audit.

use crate::common::{audit_lines, denial_lines, get, send, Fixture};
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

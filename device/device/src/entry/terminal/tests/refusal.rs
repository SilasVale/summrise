//! The closed refusal mapping for a failed upstream open.

use super::*;

/// **A FAILED OPEN MAPS TO THE CLOSED ERROR SHAPE** with the row's matrix id.
#[tokio::test]
async fn pre_open_refusals_pass_through_or_map() {
    let route = c36_route_id("terminal.stream");
    for (error, status, code) in [
        (
            UpstreamError::Unavailable,
            StatusCode::SERVICE_UNAVAILABLE,
            "entry_upstream_unavailable",
        ),
        (
            UpstreamError::Timeout,
            StatusCode::GATEWAY_TIMEOUT,
            "entry_upstream_timeout",
        ),
        (
            UpstreamError::Refused("no".to_owned()),
            StatusCode::BAD_GATEWAY,
            "entry_upstream_refused",
        ),
        (
            UpstreamError::Malformed,
            StatusCode::BAD_GATEWAY,
            "entry_upstream_malformed",
        ),
    ] {
        let answer = upstream_refusal(&error, route);
        assert_eq!(answer.status(), status);
        let body = to_bytes(answer.into_body(), usize::MAX)
            .await
            .expect("the body");
        let body: Value = serde_json::from_slice(&body).expect("the closed body");
        assert_eq!(body["error"], code);
        assert_eq!(body["route"], "terminal.stream");
        assert_eq!(body["status"], status.as_u16());
    }
}

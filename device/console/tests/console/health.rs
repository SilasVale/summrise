//! `/health` and the browser mitigations every answer carries.
//!
//! S5 P4 removed the channel, data-plane and page-capability members: the console no longer opens
//! device channels or relays the data plane, and the page reads the hub entry's `/health` for its
//! capabilities. What remains is a reduced diagnostic shape: status, registered-device count,
//! uptime and the build label.

use crate::common::{get, register_fixture_device, send, send_with_headers, signing_key, Fixture};
use axum::http::StatusCode;
use serde_json::json;

/// **EVERY ANSWER CARRIES THE BROWSER MITIGATIONS.** Measured on the live console before this
/// test: `x-frame-options`, `cache-control` and `content-type` — nothing about sniffing, referrers
/// or what the page may embed. The middleware that sets them is one layer, so one test reads them.
#[tokio::test]
async fn every_answer_carries_the_browser_mitigations() {
    let fixture = Fixture::new("security-headers");

    let (status, headers, _) = send_with_headers(fixture.app(), get("/health")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers.get("x-frame-options").and_then(|v| v.to_str().ok()),
        Some("DENY")
    );
    assert_eq!(
        headers
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        headers.get("referrer-policy").and_then(|v| v.to_str().ok()),
        Some("no-referrer")
    );
    assert_eq!(
        headers
            .get("content-security-policy")
            .and_then(|v| v.to_str().ok()),
        Some("frame-ancestors 'none'; object-src 'none'; base-uri 'self'")
    );
    assert_eq!(
        headers.get("cache-control").and_then(|v| v.to_str().ok()),
        Some("no-store"),
        "a cached page is yesterday's page"
    );
}

#[tokio::test]
async fn health_reports_status_device_count_and_uptime_without_auth() {
    let fixture = Fixture::new("health");

    let (status, body) = send(fixture.app(), get("/health")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], json!("ok"));
    assert_eq!(body["devices"], json!(0));
    assert_eq!(
        body["version"],
        json!(env!("CARGO_PKG_VERSION")),
        "the endpoint an operator checks answers which build is running"
    );
    assert!(
        body["uptime_s"].as_u64().is_some(),
        "uptime is a whole number of seconds: {body}"
    );
    assert!(
        body.get("online").is_none(),
        "the console keeps no channel, so it reports no online count: {body}"
    );

    register_fixture_device(&fixture, &signing_key(0x7c)).await;
    let (status, body) = send(fixture.app(), get("/health")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["devices"], json!(1));
}

/// `/health` is public, so it may state aggregate numbers and nothing that names anything. The
/// workspace, a device (id and operator-given name) and the retired channel members are all facts
/// a previous answer carried; none of them may appear, and every member it does carry is one of
/// the four aggregate fields.
#[tokio::test]
async fn health_carries_no_workspace_device_or_retired_channel_members() {
    let fixture = Fixture::new("health-redaction");
    let stored: serde_json::Value = serde_json::from_slice(
        &std::fs::read(fixture.config.data.join("workspace.json"))
            .expect("the workspace file is persisted"),
    )
    .expect("the workspace file is JSON");
    let workspace = stored["id"].as_str().expect("a workspace id").to_owned();
    let named = "DESKTOP-OPERATOR-NAMED";
    let (named_id, _) = fixture.register_named(&signing_key(0xa1), named).await;

    let (status, body) = send(fixture.app(), get("/health")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let text = body.to_string();
    for secret in [workspace.as_str(), named_id.as_str(), named] {
        assert!(
            !text.contains(secret),
            "the anonymous answer names {secret}: {text}"
        );
    }
    let mut members: Vec<&str> = body
        .as_object()
        .expect("a JSON object")
        .keys()
        .map(String::as_str)
        .collect();
    members.sort_unstable();
    assert_eq!(
        members,
        ["devices", "status", "uptime_s", "version"],
        "every member is a surviving aggregate field: {body}"
    );
}

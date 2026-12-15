//! `/health` and the browser mitigations every answer carries.
//!
//! Moved from `presence.rs` when C3b removed the `/fleet` route: the channel-presence and outage
//! rows those tests read are the control role's now (crate-lane handoff), while the unauthenticated
//! health counts and the browser-mitigation headers stay console-owned.

use crate::common::{
    connected_device, get, present_device, register_fixture_device, send, send_with_headers,
    signing_key, wait_until_online, Fixture, TestServer,
};
use axum::http::StatusCode;
use futures_util::SinkExt;
use serde_json::json;
use tokio_tungstenite::tungstenite::Message as WsMessage;

/// **EVERY ANSWER CARRIES THE BROWSER MITIGATIONS.** Measured on the live console before this
/// test: `x-frame-options`, `cache-control` and `content-type` — nothing about sniffing, referrers
/// or what the page may embed. The middleware that sets them is one layer, so one test reads them.
#[tokio::test]
async fn every_answer_carries_the_browser_mitigations() {
    let fixture = Fixture::new("security-headers");

    let (status, headers, _) = send_with_headers(fixture.app(), get("/health", None)).await;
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

    let (status, body) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], json!("ok"));
    assert_eq!(body["devices"], json!(0));
    assert_eq!(body["online"], json!(0), "nothing is connected yet: {body}");
    assert_eq!(
        body["version"],
        json!(env!("CARGO_PKG_VERSION")),
        "the endpoint an operator checks answers which build is running"
    );
    assert!(
        body["uptime_s"].as_u64().is_some(),
        "uptime is a whole number of seconds: {body}"
    );

    register_fixture_device(&fixture, &signing_key(0x7c)).await;
    let (status, body) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["devices"], json!(1));
    // Registered is not connected: the count that answers "is anything up" stays 0 until a channel
    // opens, which is the distinction a known-device count cannot make.
    assert_eq!(body["online"], json!(0), "{body}");
}

/// **ONLINE IS THE QUESTION.** `devices` counts the registry and stays the same whether anything is
/// connected; `online` counts the channels that are open at this instant. This opens one.
#[tokio::test]
async fn health_counts_a_connected_device_as_online() {
    let fixture = Fixture::new("health-online");
    let server = TestServer::start(&fixture.console).await;
    let (_device_id, _token, _device) = present_device(&fixture, &server, &signing_key(0x7b)).await;

    let (status, body) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["devices"], json!(1), "{body}");
    assert_eq!(
        body["online"],
        json!(1),
        "the channel the test opened is counted: {body}"
    );
}

/// **THE FIELD MOVES BOTH WAYS.** The incident of 2026-10-29 was a channel that went away; the test
/// above proves an open channel counts. This one proves a channel that drops stops counting — the
/// state an operator (or a supervisor) needs to see, and the one the old `devices` count could not
/// express.
#[tokio::test]
async fn health_stops_counting_a_device_whose_channel_closed() {
    let fixture = Fixture::new("health-offline");
    let server = TestServer::start(&fixture.console).await;
    let (_device_id, _token, device) = present_device(&fixture, &server, &signing_key(0x7a)).await;

    let (_, body) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(body["online"], json!(1), "the channel is open: {body}");

    drop(device);

    // The close is asynchronous: the channel task notices the socket ended.
    let mut last = body;
    for _ in 0..40 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let (_, body) = send(fixture.app(), get("/health", None)).await;
        if body["online"] == json!(0) {
            assert_eq!(
                body["devices"],
                json!(1),
                "the device is still known: {body}"
            );
            return;
        }
        last = body;
    }
    panic!("the dropped channel still counts as online: {last}");
}

/// C4-6: `/health` is unauthenticated, so it may state aggregate numbers and nothing that names
/// anything. The workspace, a device (id and operator-given name), the service its live channel
/// serves and the operator's session are all in the state the answer is built from; none of them
/// may appear in it, and every member it does carry is one of the aggregate fields below.
#[tokio::test]
async fn health_carries_no_workspace_device_service_or_principal_name() {
    let fixture = Fixture::new("health-redaction");
    let stored: serde_json::Value = serde_json::from_slice(
        &std::fs::read(fixture.config.data.join("workspace.json"))
            .expect("the workspace file is persisted"),
    )
    .expect("the workspace file is JSON");
    let workspace = stored["id"].as_str().expect("a workspace id").to_owned();
    let named = "DESKTOP-OPERATOR-NAMED";
    let (named_id, _) = fixture.register_named(&signing_key(0xa1), named).await;
    let server = TestServer::start(&fixture.console).await;
    // The services frame is sent before the host frame, and the host frame is what makes `/health`
    // count the channel online: seeing `online: 1` proves both frames were processed in order.
    let (connected_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xa2)).await;
    device
        .send(WsMessage::Text(
            json!({ "services": { "v": 1, "names": ["healthprobe"] } }).to_string(),
        ))
        .await
        .expect("the services frame is sent");
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop", "caps": [] } }).to_string(),
        ))
        .await
        .expect("the host frame is sent");
    let session = fixture.authenticate().await;
    wait_until_online(fixture.app(), &session, &connected_id).await;

    let (status, body) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let text = body.to_string();
    for secret in [
        workspace.as_str(),
        named_id.as_str(),
        connected_id.as_str(),
        named,
        "healthprobe",
        session.as_str(),
    ] {
        assert!(
            !text.contains(secret),
            "the unauthenticated answer names {secret}: {text}"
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
        [
            "access_configured",
            "control_pending",
            "control_stuck",
            "devices",
            "features",
            "max_epoch_credential_age_ms",
            "max_queued_frames",
            "online",
            "presence_window_ms",
            "status",
            "uptime_s",
            "version",
        ],
        "every member is an aggregate field: {body}"
    );
}

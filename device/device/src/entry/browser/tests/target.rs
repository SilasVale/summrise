//! The target MCP rows: `/mcp` and `/mcp/:id` relay to the device the caller names.
//!
//! The rows are driven directly through [`target_handle`] with the browser door's legs: the mesh
//! dial itself is the browser door's tested seam, and what is new here is the device fact check
//! in front of it.

use axum::body::Body;
use axum::http::Request;

use super::*;

/// One target-row request, answered by the handler the door dispatches to.
async fn ask(
    entry: Arc<BrowserEntry>,
    route: &'static str,
    path: &str,
    headers: &[(&str, String)],
    body: Value,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json");
    for (name, value) in headers {
        builder = builder.header(*name, value);
    }
    let request = builder
        .body(Body::from(body.to_string()))
        .expect("a request");
    let answer = target_handle(&entry, crate::entry::door::c36_route_id(route), request).await;
    let status = answer.status();
    let bytes = axum::body::to_bytes(answer.into_body(), 1024 * 1024)
        .await
        .expect("the answer body");
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

#[tokio::test]
async fn a_target_call_relays_to_the_device_the_caller_names() {
    let (entry, _, calls, _dir) = entry(Ok(route_to(&target_peer())));
    let mcp = call_request(7);
    let credential = credential_for(&target_peer(), &mcp);

    let (status, answer) = ask(
        entry,
        "mcp.device",
        &format!("/mcp/{}", target_peer()),
        &[credential_header(&credential)],
        mcp.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["result"]["content"], "TARGET-BODY");
    let seen = calls.seen.lock().expect("the call record");
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, target_peer());
    assert_eq!(seen[0].2, mcp);
    assert_eq!(seen[0].3, "7");
}

#[tokio::test]
async fn the_proxy_row_reads_the_device_from_the_body() {
    let (entry, _, calls, _dir) = entry(Ok(route_to(&target_peer())));
    let mcp = call_request(8);
    let credential = credential_for(&target_peer(), &mcp);
    let body = json!({ "device_id": target_peer(), "request": mcp });

    let (status, answer) = ask(
        entry,
        "mcp.proxy",
        "/mcp",
        &[credential_header(&credential)],
        body,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["result"]["content"], "TARGET-BODY");
    assert_eq!(calls.seen.lock().expect("the call record").len(), 1);
}

#[tokio::test]
async fn a_route_to_another_device_is_unknown_and_never_dialed() {
    let (entry, _, calls, _dir) = entry(Ok(route_to(&target_peer())));
    let mcp = call_request(9);
    let credential = credential_for(&target_peer(), &mcp);
    let other = "aa".repeat(32);

    let (status, answer) = ask(
        entry,
        "mcp.device",
        &format!("/mcp/{other}"),
        &[credential_header(&credential)],
        mcp,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer, json!({ "error": "unknown" }));
    let text = answer.to_string();
    assert!(!text.contains(&other), "no requested device id: {text}");
    assert!(!text.contains(&target_peer()), "no route target id: {text}");
    assert!(calls.seen.lock().expect("the call record").is_empty());
}

#[tokio::test]
async fn a_legacy_grant_is_refused_without_a_console_session() {
    let (entry, routes, calls, _dir) = entry(Ok(route_to(&target_peer())));
    let mcp = call_request(10);
    let credential = credential_for(&target_peer(), &mcp);
    let body = json!({ "device_id": target_peer(), "request": mcp, "grant": {} });

    let (status, answer) = ask(
        entry,
        "mcp.proxy",
        "/mcp",
        &[credential_header(&credential)],
        body,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer, json!({ "error": "unsupported_authority" }));
    assert!(routes.seen.lock().expect("the route record").is_empty());
    assert!(calls.seen.lock().expect("the call record").is_empty());
}

#[tokio::test]
async fn a_missing_credential_is_refused_before_the_route() {
    let (entry, routes, calls, _dir) = entry(Ok(route_to(&target_peer())));
    let (status, answer) = ask(
        entry,
        "mcp.device",
        &format!("/mcp/{}", target_peer()),
        &[],
        call_request(11),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
    assert_eq!(answer, json!({ "error": "unauthorized" }));
    assert!(routes.seen.lock().expect("the route record").is_empty());
    assert!(calls.seen.lock().expect("the call record").is_empty());
}

#[tokio::test]
async fn a_proxy_body_without_a_device_is_malformed() {
    let (entry, routes, calls, _dir) = entry(Ok(route_to(&target_peer())));
    let mcp = call_request(12);
    let credential = credential_for(&target_peer(), &mcp);
    let body = json!({ "request": mcp });

    let (status, answer) = ask(
        entry,
        "mcp.proxy",
        "/mcp",
        &[credential_header(&credential)],
        body,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer, json!({ "error": "malformed" }));
    assert!(routes.seen.lock().expect("the route record").is_empty());
    assert!(calls.seen.lock().expect("the call record").is_empty());
}

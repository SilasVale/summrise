//! Bearer and refusal attribution: a refused credential is fingerprinted and never
//! stored, and every refusal names the route and source it came from.

use super::*;

/// **A REFUSED BEARER IS ATTRIBUTABLE AND NEVER STORED.**
///
/// The denial row carries a truncated hash of the presented value, its length class, the
/// route and the peer, so an operator can match a stale client against the token store. It
/// carries neither the value nor a prefix of it: the hash is one-way and the length is a
/// class, so the line cannot be replayed as the credential.
#[tokio::test]
async fn a_refused_bearer_is_fingerprinted_without_storing_it() {
    let console = real_console();
    let presented = format!("srm_{}", "11".repeat(32));
    let response = console
        .router()
        .oneshot(mcp_request(
            "/mcp/all",
            Some(&format!("Bearer {presented}")),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let denials = record_lines(&console, "denials");
    let line = denials.last().expect("the refusal is a denial line");
    assert_eq!(line["kind"], json!("denied"));
    assert_eq!(line["status"], json!(401));
    assert_eq!(line["detail"], json!("unknown_api_token"));
    let expected = &crate::tokens::hash_token(&presented)[..8];
    assert_eq!(line["credential_fp"], json!(expected));
    assert_eq!(line["credential_len"], json!("64-127"));
    assert_eq!(line["route"], json!("/mcp/all"));
    assert_eq!(line["source"], json!("203.0.113.7"));
    let text = line.to_string();
    assert!(
        !text.contains(&presented),
        "the token is never stored: {line}"
    );
    assert!(
        !text.contains(&presented[4..12]),
        "not even a token prefix beyond the public `srm_` convention: {line}"
    );
    assert!(
        line["detail"].as_str().expect("a detail").len() <= 200,
        "the detail stays bounded: {line}"
    );
}

/// The per-device door names its own route template, not the caller's path segment.
#[tokio::test]
async fn a_refused_bearer_on_a_device_door_names_that_route() {
    let console = real_console();
    let presented = format!("srm_{}", "22".repeat(32));
    let response = console
        .router()
        .oneshot(mcp_request(
            &format!("/mcp/{}", "ab".repeat(32)),
            Some(&format!("Bearer {presented}")),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let denials = record_lines(&console, "denials");
    let line = denials.last().expect("the refusal is a denial line");
    assert_eq!(line["route"], json!("/mcp/:id"));
    assert_eq!(
        line["credential_fp"],
        json!(&crate::tokens::hash_token(&presented)[..8])
    );
    assert!(
        line.get("source").is_none(),
        "no peer is recorded when axum gave none: {line}"
    );
}

/// A refusal with no credential still names where it came from: the route and the peer are
/// the only attribution there is, and neither is caller-chosen.
#[tokio::test]
async fn a_refusal_without_a_bearer_still_names_the_route_and_source() {
    let console = real_console();
    let response = console
        .router()
        .oneshot(mcp_request("/mcp/all", None, Some(peer())))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let denials = record_lines(&console, "denials");
    let line = denials.last().expect("the refusal is a denial line");
    assert_eq!(line["route"], json!("/mcp/all"));
    assert_eq!(line["source"], json!("203.0.113.7"));
    assert!(
        line.get("credential_fp").is_none() && line.get("credential_len").is_none(),
        "there was no credential to fingerprint: {line}"
    );
}

/// The operator gate attributes a refusal on an ordinary route by its matched route, so the
/// source of the 401s that never carried a credential is not lost either. The ops gate does
/// the same for an ops path it refuses before dispatch.
#[tokio::test]
async fn an_operator_route_refusal_names_its_route_and_source() {
    let console = real_console();
    for uri in ["/tokens", "/ops/query"] {
        let mut request = Request::builder()
            .uri(uri)
            .body(Body::empty())
            .expect("the request builds");
        request.extensions_mut().insert(ConnectInfo(peer()));
        let response = console.router().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{uri}");

        let denials = record_lines(&console, "denials");
        let line = denials.last().expect("the refusal is a denial line");
        assert_eq!(line["route"], json!(uri), "{uri}");
        assert_eq!(line["source"], json!("203.0.113.7"), "{uri}");
    }
}

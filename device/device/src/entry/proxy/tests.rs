use std::net::SocketAddr;

use axum::extract::ConnectInfo;
use axum::http::HeaderMap;
use serde_json::json;
use summrise_protocol::{EntryReply, MAX_ENTRY_HTTP_BODY_BYTES};
use tower::ServiceExt as _;

use super::*;
use crate::entry::test_support::{self, AuthDoor};
use crate::entry::upstream::{fake::FakeControlPlane, UpstreamError};

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn reply_ok(status: u16, headers: Map<String, Value>, body: &[u8], truncated: bool) -> EntryReply {
    EntryReply::ok(json!({
        "schema": "entry.reply.v1",
        "status": status,
        "headers": Value::Object(headers),
        "body_b64": b64(body),
        "truncated": truncated,
    }))
}

fn header_map(pairs: &[(&str, Value)]) -> Map<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect()
}

fn browser(
    method: &str,
    path: &str,
    cookie: Option<String>,
    extra: &[(&str, String)],
    body: Vec<u8>,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "localhost");
    if let Some(cookie) = cookie {
        builder = builder.header("cookie", cookie);
    }
    for (name, value) in extra {
        builder = builder.header(*name, value.as_str());
    }
    builder.body(Body::from(body)).expect("a request")
}

async fn ask(door: &AuthDoor, request: Request<Body>) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut request = request;
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1234))));
    let response = door
        .router()
        .oneshot(request)
        .await
        .expect("the router answers");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a body")
        .to_vec();
    (status, headers, bytes)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("utf8")
}

/// T1: a valid cookie relays exactly once, with the closed inner shape, and the reply's
/// status/body/allowlisted header reach the browser untouched.
#[tokio::test]
async fn t1_a_valid_cookie_relays_once_and_passes_the_reply_through() {
    let door = test_support::auth_door();
    let payload = br#"{"fleet":[]}"#;
    door.control.answer(vec![Ok(reply_ok(
        200,
        header_map(&[("content-type", json!("application/json"))]),
        payload,
        false,
    ))]);
    let cookie = door.live_cookie();
    let (status, headers, body) = ask(
        &door,
        browser(
            "GET",
            "/fleet",
            Some(cookie.clone()),
            &[("accept", "application/json".into())],
            Vec::new(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, payload);
    assert_eq!(
        headers.get("content-type").and_then(|v| v.to_str().ok()),
        Some("application/json")
    );

    assert_eq!(door.control.calls(), 1);
    let seen = door.control.seen();
    let inner = &seen[0].body;
    assert_eq!(seen[0].op, ENTRY_OP_HTTP_REQUEST);
    assert_eq!(inner["schema"], "entry.request.v1");
    assert_eq!(inner["method"], "GET");
    assert_eq!(inner["route"], "fleet.list");
    assert_eq!(inner["path"], "/fleet");
    assert_eq!(inner["query"], Value::Null);
    assert_eq!(inner["body_b64"], Value::Null);
    let device = inner["entry_device"].as_str().expect("entry_device");
    assert_eq!(device.len(), 64);
    assert!(device
        .bytes()
        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    let rid = inner["request_id"].as_str().expect("request_id");
    assert_eq!(rid.len(), 32);
    assert!(rid
        .bytes()
        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    // The assertion handed to the console is the envelope JSON text, not the cookie value.
    let assertion = inner["assertion"].as_str().expect("assertion text");
    assert!(assertion.starts_with('{'), "{assertion}");
    assert!(
        !assertion.contains(&cookie),
        "the cookie value itself is never forwarded"
    );
    assert_eq!(inner["headers"]["accept"], "application/json");
}

/// T2: no cookie is a closed refusal before any upstream call.
#[tokio::test]
async fn t2_no_cookie_is_refused_with_zero_upstream_calls() {
    let door = test_support::auth_door();
    let (status, _, body) = ask(&door, browser("GET", "/fleet", None, &[], Vec::new())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(text(&body).contains("entry_auth_required"));
    assert_eq!(door.control.calls(), 0);
}

/// T3: an expired or tampered assertion is refused (R8: no refresh-then-retry), calls==0.
#[tokio::test]
async fn t3_expired_and_tampered_assertions_are_refused_with_zero_calls() {
    let door = test_support::auth_door();
    for cookie in [door.expired_cookie(), door.tampered_cookie()] {
        let (status, _, _) = ask(
            &door,
            browser("GET", "/fleet", Some(cookie), &[], Vec::new()),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(door.control.calls(), 0);
}

/// T4 (D-S3): a state-changing cookie POST with no Origin and no Sec-Fetch-Site same-origin
/// fallback is refused; a foreign origin is refused; the exact door origin, or the
/// Sec-Fetch-Site fallback, is admitted.
#[tokio::test]
async fn t4_origin_gate_on_state_changing_requests() {
    let door = test_support::auth_door();
    door.control.answer(vec![
        Ok(reply_ok(200, header_map(&[]), b"one", false)),
        Ok(reply_ok(200, header_map(&[]), b"two", false)),
    ]);
    let post = |origin: Option<&str>, fetch: Option<&str>| {
        let cookie = door.live_cookie();
        let mut extra: Vec<(&str, String)> = vec![];
        // Leak-free owned pairs via the request builder below: emulate by collecting here.
        let owned: Vec<(String, String)> = origin
            .into_iter()
            .map(|o| ("origin".to_string(), o.to_string()))
            .chain(
                fetch
                    .into_iter()
                    .map(|f| ("sec-fetch-site".to_string(), f.to_string())),
            )
            .collect();
        for (name, value) in &owned {
            extra.push((name.as_str(), value.clone()));
        }
        // `extra` borrows `owned` only until the request is built inside browser().
        browser("POST", "/tokens", Some(cookie), &extra, b"{}".to_vec())
    };
    // NOTE: `browser` consumes the pairs while `owned` is still alive in this closure scope
    // on each call (the request owns copies), so the borrow above is sound per call.
    let (status, _, _) = ask(&door, post(None, None)).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "no Origin, no Sec-Fetch fallback"
    );
    let (status, _, _) = ask(&door, post(Some("https://evil.example"), None)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "foreign origin");
    assert_eq!(door.control.calls(), 0);

    let (status, _, _) = ask(&door, post(Some("https://localhost"), None)).await;
    assert_eq!(status, StatusCode::OK, "the door's exact origin");
    let (status, _, _) = ask(&door, post(None, Some("same-origin"))).await;
    assert_eq!(status, StatusCode::OK, "the Sec-Fetch-Site fallback");
    assert_eq!(door.control.calls(), 2);
}

/// T5: the classification gate is unchanged for everything the relay does not take:
/// Target 501, Refused 403, unknown 404, bad path 400 - all with zero upstream calls.
#[tokio::test]
async fn t5_classification_gate_for_non_relayed_rows() {
    let door = test_support::auth_door();
    let cookie = door.live_cookie();
    let (status, _, body) = ask(
        &door,
        browser("POST", "/mcp/x", Some(cookie.clone()), &[], b"{}".to_vec()),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
    assert!(text(&body).contains("mcp.device"), "{}", text(&body));
    let (status, _, _) = ask(
        &door,
        browser(
            "GET",
            "/devices/abc/channel",
            Some(cookie.clone()),
            &[],
            Vec::new(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = ask(
        &door,
        browser("GET", "/nope", Some(cookie.clone()), &[], Vec::new()),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, body) = ask(
        &door,
        browser("GET", "/fleet/%2e%2e", Some(cookie), &[], Vec::new()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(text(&body).contains("entry_path_invalid"));
    assert_eq!(door.control.calls(), 0);
}

/// T6: without an auth state the C3-4 rows keep the closed 501 - no unauthenticated relay.
#[tokio::test]
async fn t6_no_auth_state_keeps_the_closed_501() {
    let state = test_support::state();
    let mut request = browser(
        "GET",
        "/fleet",
        Some("summrise_entry=whatever".into()),
        &[],
        Vec::new(),
    );
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1234))));
    let response = crate::entry::door::public_router(state)
        .oneshot(request)
        .await
        .expect("the router answers");
    assert_eq!(response.status(), StatusCode::NOT_IMPLEMENTED);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a body");
    let parsed: Value = serde_json::from_slice(&bytes).expect("JSON");
    assert_eq!(parsed["error"], "entry_not_routed");
    assert_eq!(parsed["route"], "fleet.list");
}

/// T7: upstream failures map to the closed browser codes; a bad reply is a whole 502; the
/// console's own words never reach the browser.
#[tokio::test]
async fn t7_upstream_failure_mapping() {
    let door = test_support::auth_door();
    let mut wrong_schema = reply_ok(200, header_map(&[]), b"x", false);
    wrong_schema.body["schema"] = json!("entry.reply.v999");
    let mut unpadded = reply_ok(200, header_map(&[]), b"hello", false);
    unpadded.body["body_b64"] = json!("aGVsbG8");
    let mut missing_status = reply_ok(200, header_map(&[]), b"x", false);
    missing_status
        .body
        .as_object_mut()
        .expect("object")
        .remove("status");
    door.control.answer(vec![
        Err(UpstreamError::Unavailable),
        Err(UpstreamError::Timeout),
        Err(UpstreamError::Refused("bad_assertion".into())),
        Ok(EntryReply::refused("malformed")),
        Ok(wrong_schema),
        Ok(unpadded),
        Ok(missing_status),
    ]);
    let cookie = door.live_cookie();
    let cases = [
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "entry_upstream_unavailable",
        ),
        (StatusCode::GATEWAY_TIMEOUT, "entry_upstream_timeout"),
        (StatusCode::BAD_GATEWAY, "entry_upstream_refused"),
        (StatusCode::BAD_GATEWAY, "entry_upstream_refused"),
        (StatusCode::BAD_GATEWAY, "entry_upstream_malformed"),
        (StatusCode::BAD_GATEWAY, "entry_upstream_malformed"),
        (StatusCode::BAD_GATEWAY, "entry_upstream_malformed"),
    ];
    for (want_status, want_code) in cases {
        let (status, _, body) = ask(
            &door,
            browser("GET", "/fleet", Some(cookie.clone()), &[], Vec::new()),
        )
        .await;
        assert_eq!(status, want_status, "{}", text(&body));
        let parsed: Value = serde_json::from_slice(&body).expect("JSON");
        assert_eq!(parsed["error"], want_code);
        assert_eq!(parsed["route"], "fleet.list");
        assert_eq!(parsed["status"], status.as_u16());
        assert!(
            !text(&body).contains("bad_assertion"),
            "console words never leak"
        );
        assert!(!text(&body).contains("/fleet"), "the path is never echoed");
        assert!(
            !text(&body).contains("summrise_entry"),
            "the cookie is never echoed"
        );
    }
    assert_eq!(door.control.calls(), cases.len());
}

/// T8: the plaintext bound is the derived constant - just inside relays with the serialized
/// inner at/under 8MiB, just outside is a 413 before upstream.
#[tokio::test]
async fn t8_body_bound_just_inside_and_outside() {
    let door = test_support::auth_door();
    door.control
        .answer(vec![Ok(reply_ok(200, header_map(&[]), b"ok", false))]);
    let inside = vec![b'a'; MAX_ENTRY_PLAINTEXT_BYTES - 1024];
    let (status, _, _) = ask(
        &door,
        browser(
            "POST",
            "/tokens",
            Some(door.live_cookie()),
            &[("origin", "https://localhost".into())],
            inside,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let seen = door.control.seen();
    let serialized = serde_json::to_vec(&seen[0].body).expect("serializes");
    assert!(
        serialized.len() <= MAX_ENTRY_HTTP_BODY_BYTES,
        "{} over the inner cap",
        serialized.len()
    );

    let over = vec![b'a'; MAX_ENTRY_PLAINTEXT_BYTES + 1];
    let events_before = door.events().len();
    let (status, _, body) = ask(
        &door,
        browser(
            "POST",
            "/tokens",
            Some(door.live_cookie()),
            &[("origin", "https://localhost".into())],
            over,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(text(&body).contains("entry_body_too_large"));
    assert_eq!(
        door.control.calls(),
        1,
        "the over-bound body never reaches upstream"
    );
    assert_eq!(
        door.events().len(),
        events_before,
        "a pre-upstream refusal writes no row"
    );
}

/// T9: one ingress row per relayed attempt - success and refusal alike - joining on the
/// request id, with the mapped status and the bytes actually sent back; no path/body/assertion.
#[tokio::test]
async fn t9_one_audit_row_per_relayed_attempt() {
    let door = test_support::auth_door();
    door.control.answer(vec![
        Ok(reply_ok(200, header_map(&[]), b"payload", false)),
        Err(UpstreamError::Refused("route_mismatch".into())),
    ]);
    let (status, _, body) = ask(
        &door,
        browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let success_row = door.events()[0].clone();
    let seen = door.control.seen();
    assert_eq!(success_row["kind"], "entry_route");
    assert_eq!(success_row["trace"], seen[0].body["request_id"]);
    assert_eq!(success_row["route"], "fleet.list");
    assert_eq!(success_row["target"], "console");
    assert_eq!(success_row["status"], 200);
    assert_eq!(success_row["bytes"], body.len() as u64);
    assert!(success_row["latency_ms"].as_u64().is_some());
    let row_text = success_row.to_string();
    assert!(
        !row_text.contains("/fleet"),
        "no raw path in the row: {row_text}"
    );
    assert!(
        success_row.get("path").is_none()
            && success_row.get("body").is_none()
            && success_row.get("assertion").is_none()
    );

    let (status, _, error_body) = ask(
        &door,
        browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    let events = door.events();
    assert_eq!(events.len(), 2, "exactly one row per attempt");
    assert_eq!(events[1]["status"], 502);
    assert_eq!(events[1]["bytes"], error_body.len() as u64);
    assert_eq!(
        events[1]["trace"],
        door.control.seen()[1].body["request_id"]
    );
}

/// T10 (Q4/C-1): credential carriers and every x-forwarded-* claim are stripped from the
/// inner headers; origin and ordinary headers are forwarded.
#[tokio::test]
async fn t10_request_header_filtering() {
    let door = test_support::auth_door();
    door.control
        .answer(vec![Ok(reply_ok(200, header_map(&[]), b"ok", false))]);
    let extra: Vec<(&str, String)> = vec![
        ("authorization", "Bearer secret-token".into()),
        ("x-forwarded-user", "mallory".into()),
        ("x-forwarded-proto", "https".into()),
        ("x-custom", "kept".into()),
        ("origin", "https://localhost".into()),
        ("accept", "application/json".into()),
    ];
    let (status, _, _) = ask(
        &door,
        browser(
            "GET",
            "/fleet",
            Some(door.live_cookie()),
            &extra,
            Vec::new(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let seen = door.control.seen();
    let headers = seen[0].body["headers"].as_object().expect("headers object");
    for stripped in [
        "authorization",
        "cookie",
        "host",
        "content-length",
        "x-forwarded-user",
        "x-forwarded-proto",
    ] {
        assert!(
            !headers.contains_key(stripped),
            "{stripped} reached the inner build"
        );
    }
    assert_eq!(headers["origin"], "https://localhost");
    assert_eq!(headers["accept"], "application/json");
    assert_eq!(headers["x-custom"], "kept");
}

/// T11: two overlapping relays get distinct request ids and their own replies (the in-flight
/// cap itself is the console_entry layer's existing test - I1's downgraded lock face).
#[tokio::test]
async fn t11_concurrent_relays_do_not_cross() {
    let door = test_support::auth_door_with(
        FakeControlPlane::new().with_delay(std::time::Duration::from_millis(50)),
    );
    door.control.answer(vec![
        Ok(reply_ok(200, header_map(&[]), b"first", false)),
        Ok(reply_ok(200, header_map(&[]), b"second", false)),
    ]);
    let one = browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new());
    let two = browser("GET", "/tools", Some(door.live_cookie()), &[], Vec::new());
    let (a, b) = tokio::join!(ask(&door, one), ask(&door, two));
    assert_eq!(a.0, StatusCode::OK);
    assert_eq!(b.0, StatusCode::OK);
    let mut bodies = vec![text(&a.2), text(&b.2)];
    bodies.sort();
    assert_eq!(
        bodies,
        ["first", "second"],
        "each reply reached its own browser"
    );
    let seen = door.control.seen();
    assert_ne!(seen[0].body["request_id"], seen[1].body["request_id"]);
    let mut routes: Vec<&str> = seen
        .iter()
        .map(|c| c.body["route"].as_str().expect("route"))
        .collect();
    routes.sort();
    assert_eq!(routes, ["fleet.list", "tools.list"]);
    assert_eq!(door.events().len(), 2);
}

/// T12 (Q7): a handler's non-200 status passes through as the browser status, body intact.
#[tokio::test]
async fn t12_non_200_status_passes_through() {
    let door = test_support::auth_door();
    door.control.answer(vec![
        Ok(reply_ok(
            404,
            header_map(&[("content-type", json!("text/plain"))]),
            b"missing",
            false,
        )),
        Ok(reply_ok(401, header_map(&[]), b"denied", false)),
    ]);
    let (status, headers, body) = ask(
        &door,
        browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, b"missing");
    assert_eq!(
        headers.get("content-type").and_then(|v| v.to_str().ok()),
        Some("text/plain")
    );
    let (status, _, body) = ask(
        &door,
        browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, b"denied");
}

/// T13 (Q1): a console route_mismatch refusal is a closed 502 - the literal never reaches
/// the browser.
#[tokio::test]
async fn t13_route_mismatch_is_a_closed_502() {
    let door = test_support::auth_door();
    door.control
        .answer(vec![Ok(EntryReply::refused("route_mismatch"))]);
    let (status, _, body) = ask(
        &door,
        browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    let text = text(&body);
    assert!(text.contains("entry_upstream_refused"), "{text}");
    assert!(
        !text.contains("route_mismatch"),
        "the console code never leaks: {text}"
    );
}

/// T14 (Q6/R3): a truncated reply passes its cut body through with the status and allowlisted
/// headers intact, content-length recomputed over the cut bytes - here the console's numeric
/// content-length (m-2) is accepted and then overwritten.
#[tokio::test]
async fn t14_truncated_reply_passes_through_with_recomputed_length() {
    let door = test_support::auth_door();
    door.control.answer(vec![Ok(reply_ok(
        200,
        header_map(&[
            ("content-type", json!("text/plain")),
            ("content-length", json!(999)),
        ]),
        b"partial",
        true,
    ))]);
    let (status, headers, body) = ask(
        &door,
        browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, b"partial");
    assert_eq!(
        headers.get("content-length").and_then(|v| v.to_str().ok()),
        Some("7")
    );
    assert_eq!(
        headers.get("content-type").and_then(|v| v.to_str().ok()),
        Some("text/plain")
    );
}

/// T15 (Q2/C-2): non-allowlisted reply headers are dropped, the reply stands; allowlisted
/// ones (cache-control included, checked at the assembly seam below the door's no-store
/// layer) pass.
#[tokio::test]
async fn t15_reply_header_allowlist_drops_and_keeps() {
    let door = test_support::auth_door();
    door.control.answer(vec![Ok(reply_ok(
        200,
        header_map(&[
            ("set-cookie", json!("summrise_entry=evil")),
            ("authorization", json!("Bearer evil")),
            ("x-custom", json!("dropped")),
            ("content-type", json!("application/json")),
        ]),
        b"{}",
        false,
    ))]);
    let (status, headers, _) = ask(
        &door,
        browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        headers.get("set-cookie").is_none(),
        "set-cookie never crosses"
    );
    assert!(headers.get("authorization").is_none());
    assert!(
        headers.get("x-custom").is_none(),
        "a non-allowlisted header is dropped, not fatal"
    );
    assert_eq!(
        headers.get("content-type").and_then(|v| v.to_str().ok()),
        Some("application/json")
    );

    // Below the door layers, assembly keeps the full Q2 set with values intact.
    let parsed = parse_reply(
        &EntryReply::ok(json!({
            "schema": "entry.reply.v1",
            "status": 200,
            "headers": {
                "content-type": "application/json",
                "cache-control": "max-age=60",
                "etag": "\"tag\"",
                "location": "/elsewhere",
                "content-disposition": "attachment",
                "www-authenticate": "Bearer",
                "x-other": "dropped"
            },
            "body_b64": b64(b"body"),
            "truncated": false,
        }))
        .body,
    )
    .expect("a well-formed reply parses");
    let (response, _, _) = assemble(parsed).expect("assembly");
    let kept = response.headers();
    for name in [
        "content-type",
        "cache-control",
        "etag",
        "location",
        "content-disposition",
        "www-authenticate",
    ] {
        assert!(kept.get(name).is_some(), "{name} kept");
    }
    assert!(kept.get("x-other").is_none());
}

/// T16: every pre-upstream refusal (no cookie, bad assertion, cross-origin) writes zero rows
/// and makes zero calls.
#[tokio::test]
async fn t16_pre_upstream_refusals_write_no_audit_row() {
    let door = test_support::auth_door();
    let (status, _, _) = ask(&door, browser("GET", "/fleet", None, &[], Vec::new())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, _) = ask(
        &door,
        browser(
            "GET",
            "/fleet",
            Some(door.tampered_cookie()),
            &[],
            Vec::new(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, _) = ask(
        &door,
        browser(
            "POST",
            "/tokens",
            Some(door.live_cookie()),
            &[("origin", "https://evil.example".into())],
            b"{}".to_vec(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(door.control.calls(), 0);
    assert!(
        door.events().is_empty(),
        "no ingress row without an upstream attempt"
    );
}

/// T17: a 33rd forwarded header, or a header table serializing past 8192, is refused by the
/// local validate with zero calls - never silently truncated.
#[tokio::test]
async fn t17_request_header_overflow_is_refused() {
    let door = test_support::auth_door();
    let many: Vec<(String, String)> = (0..33)
        .map(|i| (format!("x-h{i}"), "v".to_string()))
        .collect();
    let extra: Vec<(&str, String)> = many.iter().map(|(n, v)| (n.as_str(), v.clone())).collect();
    // `browser` copies the values into the request; `many` outlives the call below.
    let request = browser(
        "GET",
        "/fleet",
        Some(door.live_cookie()),
        &extra,
        Vec::new(),
    );
    let (status, _, _) = ask(&door, request).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(door.control.calls(), 0);

    let big = "a".repeat(9000);
    let (status, _, _) = ask(
        &door,
        browser(
            "GET",
            "/fleet",
            Some(door.live_cookie()),
            &[("x-big", big)],
            Vec::new(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(door.control.calls(), 0);
}

/// T18: reply header/status boundaries - 33 headers, an over-long header table, a non-lowercase
/// name, a non-string value, and statuses 0/99/600 are each a whole closed 502; the legal
/// criticals (32 headers, statuses 100 and 599) pass through.
#[tokio::test]
async fn t18_reply_boundaries() {
    let door = test_support::auth_door();
    let mut thirty_three = Map::new();
    for i in 0..33 {
        thirty_three.insert(format!("x-h{i}"), json!("v"));
    }
    let one = |reply: EntryReply| {
        door.control.answer(vec![Ok(reply)]);
    };
    one(reply_ok(200, thirty_three, b"x", false));
    let (status, _, _) = ask(
        &door,
        browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "33 reply headers");

    one(reply_ok(
        200,
        header_map(&[("x-big", json!("a".repeat(9000)))]),
        b"x",
        false,
    ));
    let (status, _, _) = ask(
        &door,
        browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_GATEWAY,
        "reply headers over 8192 serialized"
    );

    one(reply_ok(
        200,
        header_map(&[("Content-Type", json!("text/plain"))]),
        b"x",
        false,
    ));
    let (status, _, _) = ask(
        &door,
        browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_GATEWAY,
        "a non-lowercase reply header name"
    );

    one(reply_ok(
        200,
        header_map(&[("content-type", json!(123))]),
        b"x",
        false,
    ));
    let (status, _, _) = ask(
        &door,
        browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_GATEWAY,
        "a non-string reply header value"
    );

    let base = door.control.calls();
    for bad_status in [0u16, 99, 600] {
        one(reply_ok(bad_status, header_map(&[]), b"x", false));
        let (status, _, _) = ask(
            &door,
            browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "status {bad_status}");
    }
    assert_eq!(door.control.calls(), base + 3);

    let mut thirty_two = Map::new();
    thirty_two.insert("content-type".to_string(), json!("text/plain"));
    for i in 0..31 {
        thirty_two.insert(format!("x-h{i}"), json!("v"));
    }
    one(reply_ok(100, thirty_two, b"x", false));
    let (status, _, _) = ask(
        &door,
        browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
    )
    .await;
    assert_eq!(status.as_u16(), 100, "a legal critical status passes");

    one(reply_ok(599, header_map(&[]), b"x", false));
    let (status, _, _) = ask(
        &door,
        browser("GET", "/fleet", Some(door.live_cookie()), &[], Vec::new()),
    )
    .await;
    assert_eq!(status.as_u16(), 599);
}

use super::*;

// ---- C1-4b: the principal credential at the real doors (RED first) ----

use crate::mcp::test_support::credential as principal_credential;
use axum::body::Body;
use axum::http::Request;
use tower::ServiceExt;

/// A console with the C1 flag set as a deployment sets it, one registered device, and the
/// console side of that device's channel: no socket, but the frames are the real ones.
async fn c1_console(flag: bool) -> (Console, String, crate::channels::TestChannel) {
    let mut console = super::ops_http_tests::real_console();
    Arc::get_mut(&mut console.inner)
        .expect("the test owns the console")
        .c1_assertions = flag;
    let key = SigningKey::from_bytes(&[7u8; 32]);
    let device_id = hex::encode(&key.verifying_key().to_bytes());
    lock(&console.inner.devices)
        .register(&device_id, &device_id, None, &[3u8; 32], 1_000)
        .expect("the test device registers");
    let channel = console.inner.channels.open_for_test(&device_id).await;
    (console, device_id, channel)
}

fn standard_mcp_request(
    device_id: &str,
    body: &Value,
    credential: Option<&summrise_protocol::PrincipalCredential>,
) -> Request<Body> {
    let mut request = Request::builder()
        .method("POST")
        .uri(format!("/mcp/{device_id}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json");
    if let Some(credential) = credential {
        request = request.header(
            crate::mcp::PRINCIPAL_CREDENTIAL_HEADER,
            credential.to_value().to_string(),
        );
    }
    request
        .body(Body::from(body.to_string()))
        .expect("a request")
}

/// The standard request with the epoch-subkey certificate riding as a sibling member of the
/// credential header document, as a subkey-minted credential presents it.
fn standard_mcp_request_with_certificate(
    device_id: &str,
    body: &Value,
    credential: &summrise_protocol::PrincipalCredential,
    certificate: &summrise_protocol::SubkeyCertificate,
) -> Request<Body> {
    let mut document = credential.to_value();
    document
        .as_object_mut()
        .expect("a credential object")
        .insert("subkey".to_owned(), certificate.to_value());
    Request::builder()
        .method("POST")
        .uri(format!("/mcp/{device_id}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json")
        .header(
            crate::mcp::PRINCIPAL_CREDENTIAL_HEADER,
            document.to_string(),
        )
        .body(Body::from(body.to_string()))
        .expect("a request")
}

async fn body_json(response: Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body");
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

async fn frame_within(channel: &mut crate::channels::TestChannel) -> Value {
    tokio::time::timeout(Duration::from_secs(2), channel.next_frame())
        .await
        .expect("the console writes a frame")
}

async fn no_frame_within(channel: &mut crate::channels::TestChannel) -> bool {
    tokio::time::timeout(Duration::from_millis(50), channel.next_frame())
        .await
        .is_err()
}

/// The standard MCP door forwards the credential whole: one authority on the frame, the
/// holder key and proof exactly as presented, and the call's trace beside them.
#[tokio::test]
async fn a_principal_credential_is_forwarded_on_the_standard_mcp_frame() {
    let (console, device_id, mut channel) = c1_console(true).await;
    let router = console.router();
    let credential = principal_credential(&"ab".repeat(32));
    let request = standard_mcp_request(
        &device_id,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
        Some(&credential),
    );
    let call = tokio::spawn(async move { router.oneshot(request).await });

    let frame = frame_within(&mut channel).await;
    assert_eq!(frame["principal"], credential.to_value(), "{frame}");
    assert!(frame.get("grant").is_none(), "one authority: {frame}");
    assert!(frame.get("token").is_none(), "one authority: {frame}");
    assert!(
        frame.get("subkey").is_none(),
        "no certificate was presented: the root path carries no member: {frame}"
    );
    assert!(
        frame["trace"]
            .as_str()
            .is_some_and(|trace| trace.starts_with("console-")),
        "the call's trace rides the frame: {frame}"
    );
    assert_eq!(
        frame["principal"]["assertion"]["assertion"]["holder"],
        json!(credential.assertion.assertion.holder),
        "the holder binding is carried, not re-made"
    );
    assert_eq!(
        frame["principal"]["proof"],
        credential.proof.to_value(),
        "the proof is the presented one"
    );

    channel.answer(
        frame["id"].as_u64().expect("a frame id"),
        Ok(json!({ "jsonrpc": "2.0", "id": 1, "result": { "tools": [] } })),
    );
    let response = call
        .await
        .expect("the route task")
        .expect("the router answers");
    assert_eq!(response.status(), StatusCode::OK);
}

/// Step 7 (Q6): a credential presented with its certificate sibling forwards both onto the
/// standard frame - the credential as the authority and the certificate on the frame's
/// `subkey` member - so the device door can chain-check the subkey that signed it.
#[tokio::test]
async fn a_principal_certificate_sibling_is_forwarded_on_the_standard_mcp_frame() {
    let (console, device_id, mut channel) = c1_console(true).await;
    let router = console.router();
    let credential = principal_credential(&"ab".repeat(32));
    let certificate = summrise_protocol::sign_subkey(
        &ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]),
        1,
        &ed25519_dalek::SigningKey::from_bytes(&[8u8; 32]).verifying_key(),
        1_700_000_000_000,
    );
    let request = standard_mcp_request_with_certificate(
        &device_id,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
        &credential,
        &certificate,
    );
    let call = tokio::spawn(async move { router.oneshot(request).await });

    let frame = frame_within(&mut channel).await;
    assert_eq!(frame["principal"], credential.to_value(), "{frame}");
    assert_eq!(
        frame["subkey"],
        certificate.to_value(),
        "the presenting certificate is not dropped at the console: {frame}"
    );
    assert!(frame.get("grant").is_none(), "one authority: {frame}");
    assert!(frame.get("token").is_none(), "one authority: {frame}");

    channel.answer(
        frame["id"].as_u64().expect("a frame id"),
        Ok(json!({ "jsonrpc": "2.0", "id": 1, "result": { "tools": [] } })),
    );
    let response = call
        .await
        .expect("the route task")
        .expect("the router answers");
    assert_eq!(response.status(), StatusCode::OK);
}

/// Flag off: the header is not read at all, so the answer is byte-for-byte the one the same
/// request gets without it, and nothing is written to the device.
#[tokio::test]
async fn the_flag_off_ignores_the_principal_header_and_answers_exactly_as_today() {
    let (console_a, device_a, mut channel_a) = c1_console(false).await;
    let (console_b, device_b, _channel_b) = c1_console(false).await;
    let credential = principal_credential(&"ab".repeat(32));
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });

    let with_header = console_a
        .router()
        .oneshot(standard_mcp_request(&device_a, &body, Some(&credential)))
        .await
        .expect("the router answers");
    let without_header = console_b
        .router()
        .oneshot(standard_mcp_request(&device_b, &body, None))
        .await
        .expect("the router answers");

    assert_eq!(with_header.status(), without_header.status());
    assert_eq!(with_header.status(), StatusCode::UNAUTHORIZED);
    let with_bytes = axum::body::to_bytes(with_header.into_body(), 1 << 20)
        .await
        .expect("a body");
    let without_bytes = axum::body::to_bytes(without_header.into_body(), 1 << 20)
        .await
        .expect("a body");
    assert_eq!(
        with_bytes, without_bytes,
        "flag off: the ignored header changes no byte of the answer"
    );
    assert!(
        no_frame_within(&mut channel_a).await,
        "an ignored header writes no frame"
    );
}

/// One authority per request, and a value that is not one credential is refused before a frame.
#[tokio::test]
async fn a_malformed_or_doubled_authority_is_refused_before_any_frame() {
    let (console, device_id, mut channel) = c1_console(true).await;
    let credential = principal_credential(&"ab".repeat(32));
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });

    let mut request = standard_mcp_request(&device_id, &body, None);
    request.headers_mut().insert(
        crate::mcp::PRINCIPAL_CREDENTIAL_HEADER,
        HeaderValue::from_static("not json"),
    );
    let response = console
        .router()
        .oneshot(request)
        .await
        .expect("the router answers");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(response).await["error"], json!("malformed"));

    let (_session, token) = new_session(
        &console.inner,
        "token",
        &console.inner.workspace_id(),
        Role::Admin,
        PrincipalId::OWNER,
    )
    .await;
    let mut request = standard_mcp_request(&device_id, &body, Some(&credential));
    request.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {}", hex::encode(&token))
            .parse()
            .expect("a header value"),
    );
    let response = console
        .router()
        .oneshot(request)
        .await
        .expect("the router answers");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["error"],
        json!("multiple_authorities")
    );

    assert!(
        no_frame_within(&mut channel).await,
        "a refused authority writes no frame"
    );
}

/// The device's closed refusal crosses unchanged and the console adds no second authorize:
/// the local pre-check permitted the call, so there is no `tool_not_permitted` denial, only
/// the one call record the proxy always writes.
#[tokio::test]
async fn the_device_refusal_is_surfaced_unchanged_and_the_console_decides_nothing_else() {
    let (console, device_id, mut channel) = c1_console(true).await;
    let router = console.router();
    let credential = principal_credential(&"ab".repeat(32));
    let request = standard_mcp_request(
        &device_id,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                 "params": { "name": "files.read", "arguments": { "path": "notes.txt" } } }),
        Some(&credential),
    );
    let call = tokio::spawn(async move { router.oneshot(request).await });

    let frame = frame_within(&mut channel).await;
    let refusal = json!({ "jsonrpc": "2.0", "id": 1,
                          "error": { "code": -32001, "message": "not authorized" } });
    channel.answer(
        frame["id"].as_u64().expect("a frame id"),
        Err(refusal.clone()),
    );
    let response = call
        .await
        .expect("the route task")
        .expect("the router answers");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        body_json(response).await,
        refusal,
        "the device's answer is the caller's answer"
    );

    let rows = console.inner.audit.newest(20).await;
    assert!(
        !rows
            .iter()
            .any(|row| row["detail"] == json!("tool_not_permitted")),
        "no console-side authorize refused it: {rows:?}"
    );
    assert_eq!(
        rows.iter()
            .filter(|row| row["kind"] == json!("mcp"))
            .count(),
        1,
        "one call record: {rows:?}"
    );
}

/// The credential is authority material, not a loggable fact: neither the audit nor the
/// denial log may contain any part of it.
#[tokio::test]
async fn the_principal_credential_is_never_written_to_the_audit_or_the_denial_log() {
    let (console, device_id, mut channel) = c1_console(true).await;
    let credential = principal_credential(&"ab".repeat(32));
    let router = console.router();
    let request = standard_mcp_request(
        &device_id,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
        Some(&credential),
    );
    let call = tokio::spawn(async move { router.oneshot(request).await });
    let frame = frame_within(&mut channel).await;
    channel.answer(
        frame["id"].as_u64().expect("a frame id"),
        Ok(json!({ "jsonrpc": "2.0", "id": 1, "result": {} })),
    );
    let _ = call
        .await
        .expect("the route task")
        .expect("the router answers");

    // A refused header is the path that writes the denial log, so it is the one that could leak.
    let mut refused = standard_mcp_request(&device_id, &json!({}), None);
    refused.headers_mut().insert(
        crate::mcp::PRINCIPAL_CREDENTIAL_HEADER,
        HeaderValue::from_static("not json"),
    );
    let _ = console
        .router()
        .oneshot(refused)
        .await
        .expect("the router answers");

    let audit = serde_json::to_string(&console.inner.audit.newest(50).await)
        .expect("the audit rows are JSON");
    let denials = serde_json::to_string(&console.inner.denials.newest(50).await)
        .expect("the denial rows are JSON");
    for secret in [
        credential.assertion.signature.clone(),
        credential.proof.signature.clone(),
        credential.assertion.assertion.holder.clone(),
        credential.assertion.assertion.nonce.clone(),
        credential.proof.proof.nonce.clone(),
    ] {
        assert!(
            !audit.contains(&secret),
            "the audit names no credential material"
        );
        assert!(
            !denials.contains(&secret),
            "the denial log names no credential material"
        );
    }
}

/// The page door forwards the credential as the frame's whole authority, and a grant beside it
/// is refused rather than ranked.
#[tokio::test]
async fn the_page_door_forwards_the_principal_and_refuses_a_grant_beside_it() {
    let (console, device_id, mut channel) = c1_console(true).await;
    let (_session, token) = new_session(
        &console.inner,
        "token",
        &console.inner.workspace_id(),
        Role::Admin,
        PrincipalId::OWNER,
    )
    .await;
    let cookie = format!("summrise_session={}", hex::encode(&token));
    let credential = principal_credential(&"ab".repeat(32));
    let page_request = |body: &Value| {
        Request::builder()
            .method("POST")
            .uri("/mcp")
            .header(header::COOKIE, &cookie)
            // CSRF-1: a cookie-ambient write names its (derived) origin.
            .header(header::HOST, "console.test")
            .header(header::ORIGIN, "http://console.test")
            .header(header::CONTENT_TYPE, "application/json")
            .header(
                crate::mcp::PRINCIPAL_CREDENTIAL_HEADER,
                credential.to_value().to_string(),
            )
            .body(Body::from(body.to_string()))
            .expect("a request")
    };
    let body = json!({
        "device_id": device_id,
        "request": { "jsonrpc": "2.0", "id": 1, "method": "ping" },
    });
    let router = console.router();
    let request = page_request(&body);
    let call = tokio::spawn(async move { router.oneshot(request).await });
    let frame = frame_within(&mut channel).await;
    assert_eq!(frame["principal"], credential.to_value(), "{frame}");
    assert!(frame.get("token").is_none(), "one authority: {frame}");
    assert!(frame.get("grant").is_none(), "one authority: {frame}");
    assert!(
        frame.get("subkey").is_none(),
        "no certificate was presented: the root path carries no member: {frame}"
    );
    channel.answer(
        frame["id"].as_u64().expect("a frame id"),
        Ok(json!({ "jsonrpc": "2.0", "id": 1, "result": {} })),
    );
    let response = call
        .await
        .expect("the route task")
        .expect("the router answers");
    assert_eq!(response.status(), StatusCode::OK);

    let grant: GrantEnvelope = serde_json::from_value(json!({
        "grant": {
            "device_id": device_id,
            "tools": ["*"],
            "expires_at_ms": u64::MAX,
            "allow_destructive": true,
        },
        "signature": "00".repeat(64),
    }))
    .expect("a grant envelope shape");
    let response = console
        .router()
        .oneshot(page_request(&json!({
            "device_id": device_id,
            "grant": grant,
            "request": { "jsonrpc": "2.0", "id": 1, "method": "ping" },
        })))
        .await
        .expect("the router answers");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["error"],
        json!("multiple_authorities")
    );
}

/// Step 7 (Q6): the page door (`/mcp`) forwards the credential's certificate sibling on the
/// frame's `subkey` member as well, not only the standard `/mcp/:id` door. Both ingress
/// routes reach the one `RequestAuth::attach`; this pins the page route's own header read and
/// the certificate it hands the frame.
#[tokio::test]
async fn the_page_door_forwards_the_principal_certificate_sibling() {
    let (console, device_id, mut channel) = c1_console(true).await;
    let (_session, token) = new_session(
        &console.inner,
        "token",
        &console.inner.workspace_id(),
        Role::Admin,
        PrincipalId::OWNER,
    )
    .await;
    let cookie = format!("summrise_session={}", hex::encode(&token));
    let credential = principal_credential(&"ab".repeat(32));
    let certificate = summrise_protocol::sign_subkey(
        &SigningKey::from_bytes(&[9u8; 32]),
        1,
        &SigningKey::from_bytes(&[8u8; 32]).verifying_key(),
        1_700_000_000_000,
    );
    let mut document = credential.to_value();
    document["subkey"] = certificate.to_value();
    let request = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header(header::COOKIE, &cookie)
        // CSRF-1: a cookie-ambient write names its (derived) origin.
        .header(header::HOST, "console.test")
        .header(header::ORIGIN, "http://console.test")
        .header(header::CONTENT_TYPE, "application/json")
        .header(
            crate::mcp::PRINCIPAL_CREDENTIAL_HEADER,
            document.to_string(),
        )
        .body(Body::from(
            json!({
                "device_id": device_id,
                "request": { "jsonrpc": "2.0", "id": 1, "method": "ping" },
            })
            .to_string(),
        ))
        .expect("a request");
    let router = console.router();
    let call = tokio::spawn(async move { router.oneshot(request).await });
    let frame = frame_within(&mut channel).await;
    assert_eq!(frame["principal"], credential.to_value(), "{frame}");
    assert_eq!(
        frame["subkey"],
        certificate.to_value(),
        "the presenting certificate is not dropped at the page door: {frame}"
    );
    assert!(frame.get("grant").is_none(), "one authority: {frame}");
    assert!(frame.get("token").is_none(), "one authority: {frame}");
    channel.answer(
        frame["id"].as_u64().expect("a frame id"),
        Ok(json!({ "jsonrpc": "2.0", "id": 1, "result": {} })),
    );
    let response = call
        .await
        .expect("the route task")
        .expect("the router answers");
    assert_eq!(response.status(), StatusCode::OK);
}

//! The pre-auth device bootstrap (`POST /devices`, `summrise_control::preauth`): the only route
//! mounted outside the hub entry's assertion gate. A signed proof plus a one-time code is the
//! authority; the answer always carries the subkey-signed enrollment credential and its
//! certificate; every refusal is closed and unaudited.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use ed25519_dalek::{SigningKey, Verifier as _};
use serde_json::{json, Value};
use summrise_control::preauth::{register_device, router as preauth_router, REGISTRATION_SKEW_MS};
use summrise_control::serve::router as serve_router;
use summrise_control::{control_plane, hex};
use summrise_protocol::{EnrollmentEnvelope, SubkeyCertificate};

fn device_key() -> SigningKey {
    SigningKey::from_bytes(&DEVICE_A_SEED)
}

fn register_body(key: &SigningKey, id: &str, code: &str, ts_ms: u64, name: Option<&str>) -> Value {
    let signature = sign_register(key, id, code, ts_ms);
    let mut body = json!({
        "id": id,
        "public_key": public_hex_of(key),
        "code": code,
        "ts_ms": ts_ms,
        "signature": signature,
    });
    if let Some(name) = name {
        body["name"] = json!(name);
    }
    body
}

fn public_hex_of(key: &SigningKey) -> String {
    hex::encode(&key.verifying_key().to_bytes())
}

#[tokio::test]
async fn register_device_returns_row_token_subkey_enrollment_and_always_mints_it() {
    let fixture = Fixture::new("preauth-ok", Some("http://127.0.0.1:8080")).await;
    let key = device_key();
    let id = public_hex_of(&key);
    let code = fixture.enrollment_code();
    let body = register_body(&key, &id, &code, NOW, Some("alpha"));
    let router = preauth_router(fixture.state.clone());
    let answer = send(&router, Method::POST, "/devices", Some(body), None, &[]).await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);

    // The device row and the one-time channel token.
    assert_eq!(answer.body["id"], id);
    assert_eq!(answer.body["public_key"], id);
    assert_eq!(answer.body["name"], "alpha");
    assert_eq!(answer.body["registered_at_ms"], NOW);
    let channel_token = answer.body["token"].as_str().expect("channel token");
    assert_eq!(channel_token.len(), 64);
    assert!(channel_token
        .chars()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    // The registry stores only the channel token's hash.
    let stored = fixture
        .role
        .devices
        .lock()
        .unwrap()
        .get_for(&id, &fixture.workspace_id)
        .cloned()
        .expect("device registered");
    assert_eq!(stored.id, id);

    // The enrollment credential is always minted: envelope + sibling epoch-1 subkey certificate.
    let certificate =
        SubkeyCertificate::from_value(answer.body.get("subkey").expect("subkey sibling"))
            .expect("subkey certificate parses");
    assert_eq!(certificate.epoch, 1);
    certificate
        .verify_root_signature(&fixture.root_vk())
        .unwrap();
    assert_eq!(
        certificate.public_key().unwrap(),
        fixture.subkey.verifying_key()
    );
    let enrollment: EnrollmentEnvelope =
        serde_json::from_value(answer.body["enrollment"].clone()).expect("enrollment envelope");
    assert_eq!(
        enrollment.enrollment.workspace,
        fixture.workspace_id.as_hex()
    );
    assert_eq!(enrollment.enrollment.node, id);
    assert_eq!(enrollment.enrollment.peer_key, id);
    assert_eq!(enrollment.enrollment.grant_epoch, 1);
    assert_eq!(enrollment.enrollment.issued_at_ms, NOW);
    // It verifies under the certificate's subkey (which chains to the pinned root).
    let message = enrollment.canonical_message();
    let signature = ed25519_dalek::Signature::from_bytes(
        &hex::decode_64(&enrollment.signature).expect("signature hex"),
    );
    fixture
        .subkey
        .verifying_key()
        .verify(message.as_bytes(), &signature)
        .expect("enrollment verifies under the epoch subkey");
    // The same credential verifies through the shared control-plane verifier under the root
    // for the node/workspace facts (a root-signed check would refuse a subkey signature; the
    // verifier's field checks are what this exercises).
    assert!(control_plane::verify(
        &fixture.subkey.verifying_key(),
        &enrollment,
        &fixture.workspace_id.as_hex(),
        &id
    )
    .is_ok());

    // No workspace mesh record configured: the field is absent, never null.
    assert!(answer.body.get("mesh").is_none());

    // Audit: one `register` row naming the device; the fleet invalidation fact published.
    let rows = fixture.rows().await;
    let register_row = rows
        .iter()
        .find(|r| r["kind"] == "register")
        .expect("register row");
    assert_eq!(register_row["status"], 200);
    assert_eq!(register_row["device_id"], id);
    assert!(fixture.events().contains(&"fleet"));

    // The code was spent: a replay with the same signed proof is refused unknown_code.
    let replay = register_body(&key, &id, &code, NOW, None);
    let answer = send(&router, Method::POST, "/devices", Some(replay), None, &[]).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert_eq!(answer.body["error"], "unknown_code");
    assert_eq!(
        fixture.rows().await.len(),
        1,
        "pre-auth refusals are not audited"
    );
}

#[tokio::test]
async fn register_device_returns_the_workspace_mesh_record_when_configured() {
    let fixture = Fixture::new("preauth-mesh", None).await;
    // Admin writes a workspace mesh record with a pinned TLS broker.
    let pin = hex::encode(&fixture.root_vk().to_bytes());
    let answer = send(
        &serve_router(fixture.state.clone()),
        Method::POST,
        "/workspace/mesh",
        Some(json!({"broker": "https://broker.example.com", "pins": [pin]})),
        Some(fixture.admin()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);

    let key = device_key();
    let id = public_hex_of(&key);
    let code = fixture.enrollment_code();
    let answer = send(
        &preauth_router(fixture.state.clone()),
        Method::POST,
        "/devices",
        Some(register_body(&key, &id, &code, NOW, None)),
        None,
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(answer.body["mesh"]["broker"], "https://broker.example.com");
    assert_eq!(answer.body["mesh"]["pins"], json!([pin]));
}

#[tokio::test]
async fn register_device_refuses_bad_key_id_signature_time_and_code_closed() {
    let fixture = Fixture::new("preauth-refuse", Some("http://127.0.0.1:8080")).await;
    let router = preauth_router(fixture.state.clone());
    let key = device_key();
    let id = public_hex_of(&key);
    let other_key = SigningKey::from_bytes(&DEVICE_B_SEED);
    let other_id = public_hex_of(&other_key);

    let call = |body: Value| {
        let router = router.clone();
        async move { send(&router, Method::POST, "/devices", Some(body), None, &[]).await }
    };

    // 1. Public key not an Ed25519 point / wrong width: 400 invalid_public_key.
    let code = fixture.enrollment_code();
    let mut body = register_body(&key, &id, &code, NOW, None);
    body["public_key"] = json!("00".repeat(31));
    let answer = call(body).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{:?}", answer.body);
    assert_eq!(answer.body["error"], "invalid_public_key");

    // 2. id decodes to different bytes than public_key: 400 id_mismatch.
    let mut body = register_body(&key, &other_id, &code, NOW, None);
    body["id"] = json!(other_id);
    let answer = call(body).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{:?}", answer.body);
    assert_eq!(answer.body["error"], "id_mismatch");

    // 3. ts_ms outside the five-minute skew: 403 stale_timestamp.
    let body = register_body(&key, &id, &code, NOW + REGISTRATION_SKEW_MS + 1, None);
    let answer = call(body).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN, "{:?}", answer.body);
    assert_eq!(answer.body["error"], "stale_timestamp");
    let body = register_body(&key, &id, &code, NOW - REGISTRATION_SKEW_MS - 1, None);
    let answer = call(body).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert_eq!(answer.body["error"], "stale_timestamp");

    // 4. Malformed signature hex: 400 invalid_signature; wrong signer: 403 bad_signature.
    let mut body = register_body(&key, &id, &code, NOW, None);
    body["signature"] = json!("zz");
    let answer = call(body).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{:?}", answer.body);
    assert_eq!(answer.body["error"], "invalid_signature");
    let wrong_signer = sign_register(&other_key, &id, &code, NOW);
    let mut body = register_body(&key, &id, &code, NOW, None);
    body["signature"] = json!(wrong_signer);
    let answer = call(body).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN, "{:?}", answer.body);
    assert_eq!(answer.body["error"], "bad_signature");

    // 5. Unknown code: 403 unknown_code; the code is not burned by the failed signature above.
    let body = register_body(&key, &id, "00".repeat(32).as_str(), NOW, None);
    let answer = call(body).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN, "{:?}", answer.body);
    assert_eq!(answer.body["error"], "unknown_code");

    // 6. None of those refusals wrote an audit row or consumed the issued code.
    assert!(fixture.rows().await.is_empty());
    assert_eq!(
        fixture
            .role
            .codes
            .lock()
            .unwrap()
            .status(NOW)
            .outstanding_codes,
        1
    );

    // 7. The genuine proof still registers later (the code was not burned).
    let answer = call(register_body(&key, &id, &code, NOW + 1_000, Some("alpha"))).await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(fixture.rows().await.len(), 1);
}

#[tokio::test]
async fn register_device_refuses_a_revoked_peer_before_spending_the_code() {
    let fixture = Fixture::new("preauth-revoked", Some("http://127.0.0.1:8080")).await;
    let key = device_key();
    let id = public_hex_of(&key);
    // The peer id is in the signed revocation snapshot (a previous incarnation was removed).
    fixture
        .role
        .revoke_peer(&id, 1, NOW)
        .expect("revocation records");
    let code = fixture.enrollment_code();
    let answer = send(
        &preauth_router(fixture.state.clone()),
        Method::POST,
        "/devices",
        Some(register_body(&key, &id, &code, NOW, None)),
        None,
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN, "{:?}", answer.body);
    assert_eq!(answer.body["error"], "revoked_peer");
    // The code is left pending: the refusal happens before the spend.
    assert_eq!(
        fixture
            .role
            .codes
            .lock()
            .unwrap()
            .status(NOW)
            .outstanding_codes,
        1
    );
    assert!(fixture.rows().await.is_empty());
}

#[tokio::test]
async fn preauth_and_serve_routers_mount_disjoint_route_tables() {
    let fixture = Fixture::new("preauth-routers", Some("http://127.0.0.1:8080")).await;
    let preauth = preauth_router(fixture.state.clone());
    let serve = serve_router(fixture.state.clone());
    let body = json!({
        "id": "ff".repeat(32),
        "public_key": "ff".repeat(32),
        "code": "00".repeat(32),
        "ts_ms": NOW,
        "signature": "00".repeat(64)
    });
    // POST /devices is mounted only on the pre-auth router; without the signature it answers
    // a closed JSON refusal there, and 404/405 (never the handler) on the control router.
    let answer = send(
        &preauth,
        Method::POST,
        "/devices",
        Some(body.clone()),
        None,
        &[],
    )
    .await;
    assert!(
        answer.status == StatusCode::BAD_REQUEST || answer.status == StatusCode::FORBIDDEN,
        "the pre-auth handler must answer its own closed JSON refusal: {} {:?}",
        answer.status,
        answer.body
    );
    assert!(answer.body["error"].is_string(), "{:?}", answer.body);
    let answer = send(&serve, Method::POST, "/devices", Some(body), None, &[]).await;
    assert!(
        answer.status == StatusCode::NOT_FOUND || answer.status == StatusCode::METHOD_NOT_ALLOWED,
        "control router must not mount /devices: {} {:?}",
        answer.status,
        answer.body
    );
    // Control routes are not mounted on the pre-auth router.
    for (method, path) in [
        (Method::GET, "/fleet"),
        (Method::GET, "/workspace"),
        (Method::POST, "/enroll"),
        (Method::GET, "/health"),
    ] {
        let answer = send(
            &preauth,
            method.clone(),
            path,
            None,
            Some(fixture.admin()),
            &[],
        )
        .await;
        assert!(
            answer.status == StatusCode::NOT_FOUND
                || answer.status == StatusCode::METHOD_NOT_ALLOWED,
            "pre-auth router must not mount {method} {path}: {} {:?}",
            answer.status,
            answer.body
        );
    }
    // `register_device` is exported as the plain handler for in-process consumers/tests.
    let _: fn(_, _) -> _ = register_device;
}

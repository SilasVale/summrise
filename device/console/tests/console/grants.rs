//! device grants: signing, expiry and refusals.

use crate::common::{
    decode_signature, pinned_device, post_json, post_json_bearer, register_fixture_device, send,
    signing_key, Fixture, TestServer, GRANT_SEED, START_MS,
};
use axum::http::StatusCode;
use ed25519_dalek::SigningKey;
use serde_json::json;

#[tokio::test]
async fn a_valid_grant_verifies_with_the_console_grant_key() {
    let fixture = Fixture::new("grant");
    let device_key = signing_key(0x77);
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, _device) = pinned_device(&fixture, &server, &device_key).await;
    let session = fixture.authenticate().await;
    let tools = vec!["files.read".to_owned(), "terminal.create".to_owned()];

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/grants",
            &session,
            json!({
                "device_id": device_id,
                "tools": tools,
                "expires_in_s": 600,
                "allow_destructive": true,
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["grant"]["device_id"], json!(device_id));
    assert_eq!(body["grant"]["tools"], json!(tools));
    assert_eq!(body["grant"]["expires_at_ms"], json!(START_MS + 600_000));
    assert_eq!(
        body["grant"]["allow_destructive"],
        json!(true),
        "the console returns the fact it signed"
    );

    let nonce = body["grant"]["nonce"]
        .as_str()
        .expect("the grant carries the nonce it signed")
        .to_owned();
    assert_eq!(nonce.len(), 32, "sixteen bytes of hex: {nonce}");
    let epoch = body["grant"]["grant_epoch"]
        .as_u64()
        .expect("the grant carries the epoch it signed");
    let canonical = summrise_console::canonical_message(&summrise_console::Grant {
        device_id: device_id.clone(),
        tools: tools.clone(),
        expires_at_ms: START_MS + 600_000,
        allow_destructive: true,
        nonce: nonce.clone(),
        grant_epoch: epoch,
    });
    assert_eq!(
        canonical,
        format!(
            "grant\n{device_id}\n{}\n{}\ntrue\n{nonce}\n{epoch}",
            tools.join(","),
            START_MS + 600_000
        ),
        "the signed document is the five-line message plus the epoch"
    );
    let signature = decode_signature(body["signature"].as_str().expect("a hex signature"));
    let grant_key = SigningKey::from_bytes(&GRANT_SEED);
    grant_key
        .verifying_key()
        .verify_strict(canonical.as_bytes(), &signature)
        .expect("the signature verifies over the canonical message");
}

#[tokio::test]
async fn a_grant_that_does_not_ask_for_destruction_gets_false() {
    let fixture = Fixture::new("grant-default-destructive");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, _device) = pinned_device(&fixture, &server, &signing_key(0x7e)).await;
    let session = fixture.authenticate().await;

    // No `allow_destructive` field at all: destructive consent must be off.
    let grant = fixture.create_grant(&session, &device_id, 60).await;

    assert_eq!(grant["grant"]["allow_destructive"], json!(false));
    let canonical = summrise_console::canonical_message(&summrise_console::Grant {
        device_id,
        tools: vec!["files.read".to_owned()],
        expires_at_ms: START_MS + 60_000,
        allow_destructive: false,
        nonce: grant["grant"]["nonce"]
            .as_str()
            .expect("the grant carries a nonce")
            .to_owned(),
        grant_epoch: grant["grant"]["grant_epoch"]
            .as_u64()
            .expect("the grant carries an epoch"),
    });
    let signature = decode_signature(grant["signature"].as_str().expect("a hex signature"));
    SigningKey::from_bytes(&GRANT_SEED)
        .verifying_key()
        .verify_strict(canonical.as_bytes(), &signature)
        .expect("the signature covers the implicit `false`");
}

#[test]
fn the_canonical_message_is_exactly_the_agreed_string() {
    let tools = vec!["files.read".to_owned(), "terminal.create".to_owned()];
    assert_eq!(
        summrise_console::canonical_message(&summrise_console::Grant {
            device_id: "abc123".to_owned(),
            tools,
            expires_at_ms: 1_700_000_000_000,
            allow_destructive: false,
            nonce: String::new(),
            grant_epoch: 0,
        }),
        "grant\nabc123\nfiles.read,terminal.create\n1700000000000\nfalse"
    );
}

#[tokio::test]
async fn a_grant_for_an_unknown_device_is_404() {
    let fixture = Fixture::new("grant-unknown-device");
    let session = fixture.authenticate().await;

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/grants",
            &session,
            json!({
                "device_id": "ab".repeat(32),
                "tools": ["files.read"],
                "expires_in_s": 60,
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"], json!("unknown_device"));
}

#[tokio::test]
async fn a_grant_with_an_unknown_tool_is_400() {
    let fixture = Fixture::new("grant-unknown-tool");
    let device_id = register_fixture_device(&fixture, &signing_key(0x78)).await;
    let session = fixture.authenticate().await;

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/grants",
            &session,
            json!({
                "device_id": device_id,
                "tools": ["files.read", "shell.everything"],
                "expires_in_s": 60,
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], json!("unknown_tool"));
}

#[tokio::test]
async fn a_grant_with_no_tools_is_400() {
    let fixture = Fixture::new("grant-no-tools");
    let device_id = register_fixture_device(&fixture, &signing_key(0x79)).await;
    let session = fixture.authenticate().await;

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/grants",
            &session,
            json!({ "device_id": device_id, "tools": [], "expires_in_s": 60 }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], json!("empty_tools"));
}

#[tokio::test]
async fn an_expiry_over_seven_days_is_400_and_an_epoch_grant_is_bounded() {
    let fixture = Fixture::new("grant-expiry");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, _device) = pinned_device(&fixture, &server, &signing_key(0x7a)).await;
    let session = fixture.authenticate().await;

    let over = send(
        fixture.app(),
        post_json_bearer(
            "/grants",
            &session,
            json!({
                "device_id": device_id,
                "tools": ["files.read"],
                "expires_in_s": 7 * 24 * 60 * 60 + 1,
            }),
        ),
    )
    .await;
    assert_eq!(over.0, StatusCode::BAD_REQUEST);
    assert_eq!(over.1["error"], json!("expiry_too_long"));

    // The workspace opens at epoch 1, so every grant it signs is epoch-bearing: the seven-day
    // ceiling is the legacy bound, and the one maximum credential age is what applies here.
    let at_the_old_limit = send(
        fixture.app(),
        post_json_bearer(
            "/grants",
            &session,
            json!({
                "device_id": device_id,
                "tools": ["files.read"],
                "expires_in_s": 7 * 24 * 60 * 60,
            }),
        ),
    )
    .await;
    assert_eq!(at_the_old_limit.0, StatusCode::BAD_REQUEST);
    assert_eq!(
        at_the_old_limit.1["error"],
        json!("epoch_lifetime_too_long")
    );

    let at_the_max = send(
        fixture.app(),
        post_json_bearer(
            "/grants",
            &session,
            json!({
                "device_id": device_id,
                "tools": ["files.read"],
                "expires_in_s": 600,
            }),
        ),
    )
    .await;
    assert_eq!(at_the_max.0, StatusCode::OK);
    assert_eq!(
        at_the_max.1["grant"]["expires_at_ms"],
        json!(START_MS + 600_000)
    );
}

#[tokio::test]
async fn grant_signing_requires_an_operator_session() {
    let fixture = Fixture::new("grant-no-session");
    let device_id = register_fixture_device(&fixture, &signing_key(0x7b)).await;

    let (status, _) = send(
        fixture.app(),
        post_json(
            "/grants",
            json!({ "device_id": device_id, "tools": ["files.read"], "expires_in_s": 60 }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_grant_shorter_than_a_minute_is_400_and_a_minute_is_fine() {
    let fixture = Fixture::new("grant-minimum-expiry");
    let device_id = register_fixture_device(&fixture, &signing_key(0x7d)).await;
    let session = fixture.authenticate().await;

    for expires_in_s in [0, 59] {
        let (status, body) = send(
            fixture.app(),
            post_json_bearer(
                "/grants",
                &session,
                json!({
                    "device_id": device_id,
                    "tools": ["files.read"],
                    "expires_in_s": expires_in_s,
                }),
            ),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "expires_in_s={expires_in_s}"
        );
        assert_eq!(body["error"], json!("expiry_too_short"));
    }

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/grants",
            &session,
            json!({
                "device_id": device_id,
                "tools": ["files.read"],
                "expires_in_s": 60,
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["grant"]["expires_at_ms"], json!(START_MS + 60_000));
}

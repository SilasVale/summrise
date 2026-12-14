//! enrollment codes and device registration.

use crate::common::{
    get, hex, post_json, post_json_bearer, public_hex, registration_body,
    registration_body_signed_by, send, send_with_headers, signing_key, write_key, Fixture, TempDir,
    GRANT_SEED, MINUTE_MS, OPERATOR_TOKEN, START_MS,
};
use axum::http::header;
use axum::http::StatusCode;
use serde_json::json;
use sha2::Digest;
use std::fs;
use std::path::Path;
use summrise_console::Config;
use summrise_console::Console;
use summrise_console::OpsPolicy;

const ENROLLMENT_TTL_MS: u64 = 15 * MINUTE_MS;

fn fixture_config(dir: &TempDir, token: Option<&Path>, grant_key: Option<&Path>) -> Config {
    Config {
        operator_token_file: token
            .map(Path::to_path_buf)
            .unwrap_or_else(|| dir.join("operator.token")),
        grant_key_file: grant_key
            .map(Path::to_path_buf)
            .unwrap_or_else(|| dir.join("grant.key")),
        subkey: None,
        data: dir.join("data"),
        bind: std::net::Ipv4Addr::LOCALHOST.into(),
        port: 0,
        version: env!("CARGO_PKG_VERSION").to_owned(),
        entry_listener: false,
        access: None,
        trusted_proxy: None,
        ops_policy: OpsPolicy::default(),
        mesh_broker: None,
        mesh_broker_trust: summrise_mesh::BrokerTrust::default(),
        ops_frame_upstream: None,
        ops_device_token_file: None,
        ops_frame_device: None,
    }
}

#[tokio::test]
async fn enrollment_requires_an_operator_session() {
    let fixture = Fixture::new("enroll-no-session");

    let (status, body) = send(fixture.app(), post_json("/enroll", json!({}))).await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({ "error": "unauthorized" }));
}

#[tokio::test]
async fn enrollment_status_requires_an_operator_session() {
    let fixture = Fixture::new("enroll-status-no-session");

    let (status, body) = send(fixture.app(), get("/enroll/status", None)).await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({ "error": "unauthorized" }));
}

#[cfg(unix)]
fn mode_of(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .expect("the file exists")
        .permissions()
        .mode()
        & 0o777
}

#[tokio::test]
async fn enrollment_codes_are_stored_hashed_and_never_in_cleartext() {
    let fixture = Fixture::new("codes-hashed");
    let session = fixture.authenticate().await;
    let (code, expires_at_ms) = fixture.enroll(&session).await;

    let on_disk = fs::read_to_string(fixture.config.data.join("codes.json"))
        .expect("the codes file is readable");
    assert!(
        !on_disk.contains(&code),
        "the issued code must not be persisted: {on_disk}"
    );
    let digest = sha2::Sha256::digest(code.as_bytes());
    assert!(
        on_disk.contains(&hex(&digest)),
        "the file stores sha256(code) as its key: {on_disk}"
    );
    assert!(
        on_disk.contains(&format!("\"expires_at_ms\":{expires_at_ms}")),
        "the expiry stays alongside the hash: {on_disk}"
    );

    // A restart re-reads the hash, not the code, and the code still spends exactly once.
    let restarted = fixture.restart();
    let (status, body) = send(
        restarted.router(),
        post_json(
            "/devices",
            registration_body(&signing_key(0x87), &code, fixture.now_ms()),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "registration: {body}");
}

#[cfg(unix)]
#[tokio::test]
async fn the_registry_and_enrollment_file_are_written_mode_0600() {
    let fixture = Fixture::new("private-files");
    let session = fixture.authenticate().await;
    fixture.enroll(&session).await;
    fixture.register(&signing_key(0x88)).await;

    for name in ["codes.json", "devices.json"] {
        let path = fixture.config.data.join(name);
        assert_eq!(
            mode_of(&path),
            0o600,
            "{name} holds a credential-grade secret and must not be readable by others"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_world_readable_codes_file_is_refused_at_startup() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new("world-readable-codes");
    let token = dir.join("operator.token");
    write_key(&token, &OPERATOR_TOKEN);
    let grant_key = dir.join("grant.key");
    write_key(&grant_key, &GRANT_SEED);
    let data = dir.join("data");
    fs::create_dir_all(&data).expect("the data directory is creatable");
    let codes = data.join("codes.json");
    fs::write(&codes, "[]").expect("the codes fixture is written");
    fs::set_permissions(&codes, fs::Permissions::from_mode(0o644))
        .expect("the test can loosen the mode");
    let config = fixture_config(&dir, None, None);

    let error = Console::load(&config)
        .err()
        .expect("a world-readable codes file must not start");
    let message = error.to_string();

    assert!(
        message.contains(&codes.display().to_string()) && message.contains("0600"),
        "the error names the file and the required mode: {message}"
    );
}

#[cfg(unix)]
#[test]
fn a_world_readable_registry_is_refused_at_startup() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new("world-readable-registry");
    let token = dir.join("operator.token");
    write_key(&token, &OPERATOR_TOKEN);
    let grant_key = dir.join("grant.key");
    write_key(&grant_key, &GRANT_SEED);
    let data = dir.join("data");
    fs::create_dir_all(&data).expect("the data directory is creatable");
    let registry = data.join("devices.json");
    fs::write(&registry, "[]").expect("the registry fixture is written");
    fs::set_permissions(&registry, fs::Permissions::from_mode(0o644))
        .expect("the test can loosen the mode");
    let config = fixture_config(&dir, None, None);

    let error = Console::load(&config)
        .err()
        .expect("a world-readable registry must not start");
    let message = error.to_string();

    assert!(
        message.contains(&registry.display().to_string()) && message.contains("0600"),
        "the error names the file and the required mode: {message}"
    );
}

#[cfg(unix)]
#[test]
fn an_operator_token_readable_by_others_is_refused() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new("world-readable-operator-token");
    let token = dir.join("operator.token");
    write_key(&token, &OPERATOR_TOKEN);
    fs::set_permissions(&token, fs::Permissions::from_mode(0o644))
        .expect("the test can loosen the mode");
    let grant_key = dir.join("grant.key");
    write_key(&grant_key, &GRANT_SEED);
    fs::create_dir_all(dir.join("data")).expect("the data directory is creatable");
    let config = fixture_config(&dir, None, None);

    let error = Console::load(&config)
        .err()
        .expect("a world-readable operator token must not start");
    let message = error.to_string();

    assert!(
        message.contains("--operator-token-file")
            && message.contains(&token.display().to_string())
            && message.contains("0600"),
        "the error names the flag, the file and the required mode: {message}"
    );
}

#[cfg(unix)]
#[test]
fn a_new_data_directory_is_created_mode_0700() {
    let dir = TempDir::new("private-data-dir");
    let token = dir.join("operator.token");
    write_key(&token, &OPERATOR_TOKEN);
    let grant_key = dir.join("grant.key");
    write_key(&grant_key, &GRANT_SEED);
    let config = fixture_config(&dir, None, None);

    Console::load(&config).expect("the console creates its data directory");

    assert_eq!(
        mode_of(&config.data),
        0o700,
        "the directory that holds the registry and codes is not world-readable"
    );
}

#[test]
fn a_missing_operator_token_file_is_a_startup_error_naming_the_flag() {
    let dir = TempDir::new("missing-token");
    fs::create_dir_all(dir.join("data")).expect("the data directory is creatable");
    let missing = dir.join("does-not-exist");
    let config = fixture_config(&dir, Some(&missing), None);

    let error = Console::load(&config)
        .err()
        .expect("a missing token file must not start");
    let message = error.to_string();

    assert!(
        message.contains("--operator-token-file"),
        "the error names the flag: {message}"
    );
    assert!(
        message.contains(&missing.display().to_string()),
        "the error names the path: {message}"
    );
}

#[test]
fn a_missing_grant_key_file_is_a_startup_error_naming_the_flag() {
    let dir = TempDir::new("missing-grant-key");
    let token = dir.join("operator.token");
    write_key(&token, &OPERATOR_TOKEN);
    fs::create_dir_all(dir.join("data")).expect("the data directory is creatable");
    let missing = dir.join("does-not-exist");
    let config = fixture_config(&dir, None, Some(&missing));

    let error = Console::load(&config)
        .err()
        .expect("a missing grant key must not start");
    let message = error.to_string();

    assert!(
        message.contains("--grant-key-file"),
        "the error names the flag: {message}"
    );
}

#[cfg(unix)]
#[test]
fn a_grant_key_file_that_is_readable_by_others_is_refused() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new("world-readable-grant-key");
    let token = dir.join("operator.token");
    write_key(&token, &OPERATOR_TOKEN);
    fs::create_dir_all(dir.join("data")).expect("the data directory is creatable");
    let grant_key = dir.join("grant.key");
    write_key(&grant_key, &GRANT_SEED);
    fs::set_permissions(&grant_key, fs::Permissions::from_mode(0o644))
        .expect("the test can loosen the mode");
    let config = fixture_config(&dir, None, None);

    let error = Console::load(&config)
        .err()
        .expect("a world-readable grant key must not start");
    let message = error.to_string();

    assert!(
        message.contains("--grant-key-file") && message.contains("0600"),
        "the error names the flag and the required mode: {message}"
    );
}

#[test]
fn a_malformed_operator_token_file_is_a_startup_error_naming_the_flag() {
    let dir = TempDir::new("bad-token");
    let token = dir.join("operator.token");
    fs::write(&token, "not hex\n").expect("the token fixture is written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&token, fs::Permissions::from_mode(0o600))
            .expect("the malformed fixture is still private");
    }
    let grant_key = dir.join("grant.key");
    write_key(&grant_key, &GRANT_SEED);
    fs::create_dir_all(dir.join("data")).expect("the data directory is creatable");
    let config = fixture_config(&dir, None, None);

    let error = Console::load(&config)
        .err()
        .expect("a malformed token must not start");

    assert!(
        error.to_string().contains("--operator-token-file"),
        "the error names the flag: {error}"
    );
}

#[test]
fn the_grant_key_file_stays_parseable_after_a_restart() {
    let dir = TempDir::new("grant-key-reload");
    let token = dir.join("operator.token");
    write_key(&token, &OPERATOR_TOKEN);
    let grant_key = dir.join("grant.key");
    write_key(&grant_key, &GRANT_SEED);
    fs::create_dir_all(dir.join("data")).expect("the data directory is creatable");
    let config = fixture_config(&dir, None, None);

    Console::load(&config).expect("the fixture key loads on the first start");
    Console::load(&config).expect("the same key loads on a restart");
}

#[tokio::test]
async fn enrollment_codes_are_random_and_expire_after_fifteen_minutes() {
    let fixture = Fixture::new("enroll");
    let session = fixture.authenticate().await;

    let (code, expires_at_ms) = fixture.enroll(&session).await;
    assert_eq!(code.len(), 64, "an enrollment code is 32 bytes of hex");
    assert!(
        code.chars().all(|character| character.is_ascii_hexdigit()),
        "an enrollment code is hex: {code}"
    );
    assert_eq!(expires_at_ms, START_MS + ENROLLMENT_TTL_MS);

    let (other, _) = fixture.enroll(&session).await;
    assert_ne!(code, other, "every enrollment code is fresh randomness");

    fixture.advance_ms(ENROLLMENT_TTL_MS);
    let key = signing_key(0x80);
    let (status, body) = fixture
        .register_with_code(&key, &code, fixture.now_ms())
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], json!("unknown_code"));
}

#[tokio::test]
async fn at_most_sixteen_enrollment_codes_are_outstanding() {
    let fixture = Fixture::new("enroll-cap");
    let session = fixture.authenticate().await;

    for _ in 0..16 {
        fixture.enroll(&session).await;
    }

    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/enroll", &session, json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"], json!("too_many_codes"));

    fixture.advance_ms(ENROLLMENT_TTL_MS);
    let (status, _) = send(
        fixture.app(),
        post_json_bearer("/enroll", &session, json!({})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "expired codes stop counting toward the cap"
    );
}

#[tokio::test]
async fn enrollment_success_keeps_the_code_and_adds_outstanding_metadata() {
    let fixture = Fixture::new("enroll-success-metadata");
    let session = fixture.authenticate().await;

    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/enroll", &session, json!({})),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "enrollment: {body}");
    let code = body["code"]
        .as_str()
        .expect("the successful response still carries the one-time code");
    assert_eq!(code.len(), 64, "the code is still 32 bytes of hex");
    assert!(
        code.chars().all(|character| character.is_ascii_hexdigit()),
        "the code is still hex: {code}"
    );
    let expires_at_ms = START_MS + ENROLLMENT_TTL_MS;
    let mut expected = json!({
        "expires_at_ms": expires_at_ms,
        "outstanding_codes": 1,
        "earliest_expires_at_ms": expires_at_ms,
    });
    expected["code"] = json!(code);
    assert_eq!(
        body, expected,
        "the response adds only count and earliest expiry; it never adds a hash"
    );
}

#[tokio::test]
async fn enrollment_status_ignores_expired_codes_and_decrements_after_consumption() {
    let fixture = Fixture::new("enroll-status-live");
    let session = fixture.authenticate().await;

    let (status, body) = send(fixture.app(), get("/enroll/status", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "status: {body}");
    assert_eq!(
        body,
        json!({ "outstanding_codes": 0, "earliest_expires_at_ms": null }),
        "an empty status has exactly two non-secret fields"
    );

    let (first, first_expiry) = fixture.enroll(&session).await;
    fixture.advance_ms(1_000);
    let (_second, second_expiry) = fixture.enroll(&session).await;
    assert_eq!(first_expiry, START_MS + ENROLLMENT_TTL_MS);
    assert_eq!(second_expiry, START_MS + 1_000 + ENROLLMENT_TTL_MS);

    let (status, body) = send(fixture.app(), get("/enroll/status", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "status: {body}");
    assert_eq!(
        body,
        json!({
            "outstanding_codes": 2,
            "earliest_expires_at_ms": first_expiry,
        }),
        "status names the earliest live code without exposing either code or hash"
    );

    let (status, _) = fixture
        .register_with_code(&signing_key(0x85), &first, fixture.now_ms())
        .await;
    assert_eq!(status, StatusCode::OK, "the first code is consumed");
    let (status, body) = send(fixture.app(), get("/enroll/status", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "status: {body}");
    assert_eq!(
        body,
        json!({
            "outstanding_codes": 1,
            "earliest_expires_at_ms": second_expiry,
        }),
        "spending one code frees exactly one slot"
    );

    fixture.advance_ms(second_expiry - fixture.now_ms());
    let (status, body) = send(fixture.app(), get("/enroll/status", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "status: {body}");
    assert_eq!(
        body,
        json!({ "outstanding_codes": 0, "earliest_expires_at_ms": null }),
        "a code at its exact expiry no longer holds a slot"
    );
}

#[tokio::test]
async fn enrollment_cap_refusal_carries_recovery_metadata_and_a_matching_retry_after() {
    let fixture = Fixture::new("enroll-cap-metadata");
    let session = fixture.authenticate().await;

    for _ in 0..16 {
        fixture.enroll(&session).await;
    }

    let (status, headers, body) = send_with_headers(
        fixture.app(),
        post_json_bearer("/enroll", &session, json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"], json!("too_many_codes"));
    let message = body["message"]
        .as_str()
        .expect("the cap refusal explains how to recover");
    assert!(message.contains("16 pairing codes"), "{message}");
    assert!(message.contains("next one frees"), "{message}");
    assert!(
        message.contains("sooner if a machine spends one"),
        "{message}"
    );
    let earliest_expiry = START_MS + ENROLLMENT_TTL_MS;
    assert_eq!(
        body,
        json!({
            "error": "too_many_codes",
            "message": message,
            "retry_after_ms": ENROLLMENT_TTL_MS,
            "outstanding_codes": 16,
            "earliest_expires_at_ms": earliest_expiry,
        }),
        "the refusal adds only recovery metadata, never a code or hash"
    );
    assert_eq!(
        headers
            .get(header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok()),
        Some("900"),
        "the HTTP header advertises the same wait in whole seconds"
    );

    fixture.advance_ms(ENROLLMENT_TTL_MS);
    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/enroll", &session, json!({})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the expired codes stop counting at their exact expiry: {body}"
    );
    assert_eq!(body["outstanding_codes"], json!(1));
    assert_eq!(
        body["earliest_expires_at_ms"],
        json!(START_MS + 2 * ENROLLMENT_TTL_MS)
    );
}

#[tokio::test]
async fn a_spent_enrollment_code_is_refused_and_does_not_survive_a_restart() {
    let fixture = Fixture::new("spent-code");
    let key = signing_key(0x81);
    let session = fixture.authenticate().await;
    let (code, _) = fixture.enroll(&session).await;
    let (unspent, _) = fixture.enroll(&session).await;

    let (status, body) = fixture
        .register_with_code(&key, &code, fixture.now_ms())
        .await;
    assert_eq!(status, StatusCode::OK);
    let token = body["token"].as_str().expect("a device token").to_owned();
    assert_eq!(token.len(), 64, "a device token is 32 bytes of hex");
    let on_disk = fs::read_to_string(fixture.config.data.join("devices.json"))
        .expect("the registry is readable");
    assert!(
        on_disk.contains("token_hash"),
        "the registry stores the token's hash: {on_disk}"
    );
    assert!(
        !on_disk.contains(&token),
        "the registry never stores the device token itself"
    );

    let (status, body) = fixture
        .register_with_code(&key, &code, fixture.now_ms())
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], json!("unknown_code"));

    let restarted = fixture.restart();
    let (status, body) = send(
        restarted.router(),
        post_json("/devices", registration_body(&key, &code, fixture.now_ms())),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "a restart must not resurrect a spent code"
    );
    assert_eq!(body["error"], json!("unknown_code"));

    let (status, _) = send(
        restarted.router(),
        post_json(
            "/devices",
            registration_body(&signing_key(0x86), &unspent, fixture.now_ms()),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "an unspent code survives a restart");
}

#[tokio::test]
async fn a_registration_with_an_unknown_code_is_403() {
    let fixture = Fixture::new("unknown-code");
    let key = signing_key(0x82);

    let (status, body) = fixture
        .register_with_code(&key, &"cd".repeat(32), fixture.now_ms())
        .await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], json!("unknown_code"));
}

#[tokio::test]
async fn a_registration_timestamp_outside_five_minutes_is_refused() {
    let fixture = Fixture::new("stale-timestamp");
    let key = signing_key(0x83);
    let session = fixture.authenticate().await;
    let (code, _) = fixture.enroll(&session).await;
    let now = fixture.now_ms();

    for ts_ms in [now + 5 * MINUTE_MS + 1, now - 5 * MINUTE_MS - 1] {
        let (status, body) = fixture.register_with_code(&key, &code, ts_ms).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "ts_ms={ts_ms} must be outside the ±5 min window"
        );
        assert_eq!(body["error"], json!("stale_timestamp"));
    }

    // The refused attempts must not have spent the code.
    let (status, _) = fixture
        .register_with_code(&key, &code, now + 5 * MINUTE_MS)
        .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "exactly five minutes of skew is inside the window"
    );
}

#[tokio::test]
async fn a_registration_signature_from_another_key_is_refused() {
    let fixture = Fixture::new("wrong-signature");
    let key = signing_key(0x84);
    let impostor = signing_key(0x85);
    let session = fixture.authenticate().await;
    let (code, _) = fixture.enroll(&session).await;
    let now = fixture.now_ms();
    let id = public_hex(&key);

    let body = registration_body_signed_by(&impostor, &id, &code, now);
    // The public key is the device's; only the signature comes from the impostor.
    let mut body = body;
    body["public_key"] = json!(id);
    let (status, response) = send(fixture.app(), post_json("/devices", body)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(response["error"], json!("bad_signature"));

    let (status, _) = fixture.register_with_code(&key, &code, now).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a refused signature must not spend the code"
    );
}

#[tokio::test]
async fn a_device_registers_under_its_own_public_key() {
    let fixture = Fixture::new("register");
    let key = signing_key(0x33);
    let public_key = public_hex(&key);
    let session = fixture.authenticate().await;
    let (code, _) = fixture.enroll(&session).await;

    let (status, body) = fixture
        .register_with_code(&key, &code, fixture.now_ms())
        .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], json!(public_key));
    assert_eq!(body["public_key"], json!(public_key));
    assert_eq!(body["registered_at_ms"], json!(START_MS));
    assert_eq!(body["last_seen_ms"], json!(START_MS));
    assert_eq!(
        body["token"].as_str().expect("a device token").len(),
        64,
        "registration returns the device token once"
    );

    let (status, list) = send(fixture.app(), get("/fleet", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list.as_array().expect("a list").len(), 1);
    assert_eq!(list[0]["id"], json!(public_key));
    assert_eq!(list[0]["last_seen_ms"], json!(START_MS));
    assert!(
        list[0].get("token").is_none() && list[0].get("token_hash").is_none(),
        "the token and its hash never leave the registry: {list}"
    );
}

#[tokio::test]
async fn re_registering_updates_last_seen_and_keeps_registered_at() {
    let fixture = Fixture::new("re-register");
    let key = signing_key(0x44);

    let session = fixture.authenticate().await;
    let (code, _) = fixture.enroll(&session).await;
    let (status, _) = fixture.register_with_code(&key, &code, START_MS).await;
    assert_eq!(status, StatusCode::OK);

    fixture.advance_ms(5_000);
    let session = fixture.authenticate().await;
    let (code, _) = fixture.enroll(&session).await;
    let (status, body) = fixture
        .register_with_code(&key, &code, fixture.now_ms())
        .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["registered_at_ms"], json!(START_MS));
    assert_eq!(body["last_seen_ms"], json!(START_MS + 5_000));

    let (_, list) = send(fixture.app(), get("/fleet", Some(&session))).await;
    assert_eq!(
        list.as_array().expect("a list").len(),
        1,
        "no duplicate entry"
    );
}

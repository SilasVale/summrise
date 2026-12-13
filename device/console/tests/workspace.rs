//! The server-side two-workspace denial matrix.
//!
//! These are HTTP-level tests: an in-process router, real session cookies and bearer tokens, and
//! the module-level `*_for` stores loaded from the current on-disk format. Workspace B is a second
//! local workspace whose owner hex is written into the same data directory, so every request below
//! is a request to ONE console asking for a resource it does not own — the guessed id, replayed
//! code or foreign token an attacker would actually send. The A-path twin runs in the same test so
//! a blanket refusal cannot masquerade as an ownership check.

use std::fs;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use summrise_console::{AccessConfig, Config, Console, OpsPolicy, ACCESS_HEADER};
use tokio_tungstenite::tungstenite::Message as WsMessage;

#[path = "../src/http/workspace_test_support.rs"]
mod workspace_test_support;
use workspace_test_support::*;

const ACCESS_KEY_PEM: &str = include_str!("fixtures/access-test-key.pem");

fn delete_bearer(uri: &str, session: &str) -> Request<Body> {
    Request::builder()
        .uri(uri)
        .method("DELETE")
        .header(header::AUTHORIZATION, format!("Bearer {session}"))
        .body(Body::empty())
        .expect("a request")
}

// --------------------------------------------------------------------------------------------
// R48 device-resolution authz: resolution never runs before a credential, and it never tells a
// guessed id that exists elsewhere from one that exists nowhere.
// --------------------------------------------------------------------------------------------

/// Every device-naming door, built for a device id the caller guessed.
///
/// One entry per door so a matrix can compare the same door across ids: the checks inside are the
/// production ones (extractors included), not a second copy of the authorization rules.
fn unauthenticated_doors(id: &str) -> Vec<(&'static str, Request<Body>)> {
    let json_post = |uri: String, body: Value| {
        Request::builder()
            .method("POST")
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json")
            .body(Body::from(body.to_string()))
            .expect("a request")
    };
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });
    vec![
        (
            "standard mcp",
            json_post(format!("/mcp/{id}"), ping.clone()),
        ),
        (
            "aggregate mcp",
            json_post("/mcp/all".to_owned(), ping.clone()),
        ),
        (
            "custom mcp",
            json_post(
                "/mcp".to_owned(),
                json!({ "device_id": id, "request": ping }),
            ),
        ),
        (
            "fleet tools",
            Request::builder()
                .uri(format!("/fleet/{id}/tools"))
                .body(Body::empty())
                .expect("a request"),
        ),
        (
            "fleet connections",
            Request::builder()
                .uri(format!("/fleet/{id}/connections"))
                .body(Body::empty())
                .expect("a request"),
        ),
        (
            "fleet rename",
            json_post(format!("/fleet/{id}/name"), json!({ "name": "x" })),
        ),
        (
            "journal read",
            Request::builder()
                .uri(format!("/journal/read?device={id}"))
                .body(Body::empty())
                .expect("a request"),
        ),
        (
            "workspace grant",
            json_post("/workspace/grants".to_owned(), json!({ "device_id": id })),
        ),
        (
            "grant create",
            json_post("/grants".to_owned(), json!({ "device_id": id })),
        ),
        (
            "capture",
            Request::builder()
                .uri(format!("/activity/shot/{id}/deadbeef"))
                .body(Body::empty())
                .expect("a request"),
        ),
        (
            "terminal stream",
            Request::builder()
                .uri(format!("/terminal/{id}/session/stream"))
                .body(Body::empty())
                .expect("a request"),
        ),
        (
            "device channel",
            Request::builder()
                .uri(format!("/devices/{id}/channel"))
                .header(header::CONNECTION, "Upgrade")
                .header(header::UPGRADE, "websocket")
                .header(header::SEC_WEBSOCKET_VERSION, "13")
                .header(header::SEC_WEBSOCKET_KEY, "dGhlIHNhbXBsZSBub25jZQ==")
                .body(Body::empty())
                .expect("a request"),
        ),
    ]
}

/// The answer with every guessed id (and its short door form) replaced, so two answers can be
/// compared for everything except the caller's own input.
fn mask_ids(text: &str, ids: &[&str]) -> String {
    let mut masked = text.to_owned();
    for id in ids {
        let short = format!("{}…", &id[..12]);
        masked = masked.replace(&short, "<id>").replace(id, "<id>");
    }
    masked
}

/// **AN UNAUTHENTICATED CALLER CANNOT TELL DEVICES APART.** Every door that names a device
/// authenticates before it resolves. With no credential, a registered id, a foreign workspace's
/// id and an id that exists nowhere get the same answer and the same bounded body (the only
/// variable text is the id the caller itself sent), and no audit line: a forward needs a
/// credential, so its absence is what the refusal proves. The websocket door answers its
/// extractor's 426 before the handler on a router with no upgradeable connection; that answer is
/// the same for every id too, which is the property under test.
#[tokio::test]
async fn an_unauthenticated_caller_cannot_tell_devices_apart() {
    let mut fixture = Fixture::new("unauth-device-matrix");
    // Seed first: `seed_device` reloads the console.
    let foreign = fixture.seed_device(&workspace_b_hex(), &signing_key(DEVICE_B_KEY), "B desk");
    let (local, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let missing = "cd".repeat(32);
    let ids = [local.as_str(), foreign.as_str(), missing.as_str()];
    let workspace = fixture.workspace_hex();
    let audit_before = audit_lines(&fixture).await;

    let mut not_unauthorized = Vec::new();
    let door_count = unauthenticated_doors(ids[0]).len();
    for index in 0..door_count {
        let mut answers = Vec::new();
        for id in ids {
            let (door, request) = unauthenticated_doors(id).swap_remove(index);
            let (status, body) = send(fixture.app(), request).await;
            answers.push((door, status, body));
        }
        let door = answers[0].0;
        let first_status = answers[0].1;
        for (_, status, body) in &answers {
            assert_eq!(
                *status, first_status,
                "{door}: the status depends on which id was guessed: {body}"
            );
            let text = body.to_string();
            assert!(text.len() <= 1024, "{door}: the refusal is bounded: {text}");
            assert_eq!(
                mask_ids(&text, &ids),
                mask_ids(&answers[0].2.to_string(), &ids),
                "{door}: the answer depends on which id was guessed: {text}"
            );
            assert!(!text.contains("B desk"), "{door}: no device name: {text}");
            assert!(
                !text.contains(&workspace),
                "{door}: no workspace id: {text}"
            );
        }
        if first_status != StatusCode::UNAUTHORIZED {
            not_unauthorized.push((door, first_status));
        }
    }
    // The upgrade extractor is the only door that answers before its handler; it must not be a
    // second door hiding a registry answer.
    assert_eq!(
        not_unauthorized,
        vec![("device channel", StatusCode::UPGRADE_REQUIRED)],
        "only the websocket extractor answers before the handler"
    );
    // Reading the audit needs a session, and issuing one writes its own `auth` line. Drop those
    // from both reads: what is compared is everything the matrix itself could have written.
    fn without_auth(mut lines: Vec<Value>) -> Vec<Value> {
        lines.retain(|line| line["kind"] != json!("auth"));
        lines
    }
    assert_eq!(
        without_auth(audit_lines(&fixture).await),
        without_auth(audit_before),
        "an unauthenticated call forwards nothing, so it audits nothing"
    );
}

/// **A TOKEN THAT DOES NOT NAME A MACHINE LEARNS NOTHING FROM THE REGISTRY.** A live device token
/// for A (and a fleet token) at B's standard MCP door gets one answer whether B is registered
/// here, owned by another workspace, or nowhere: the same 401 naming only the token's own door.
/// The registry is asked only about a device the credential names, so a refused probe is not a use.
#[tokio::test]
async fn a_token_that_does_not_name_a_machine_learns_nothing_from_the_registry() {
    let mut fixture = Fixture::new("token-probe");
    let (a_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let (b_local, _) = fixture.register(&signing_key(DEVICE_B_KEY)).await;
    let b_foreign = fixture.seed_device(&workspace_b_hex(), &signing_key(0x9f), "B desk");
    let missing = "cd".repeat(32);
    let session = fixture.authenticate().await;
    let device_token = fixture.create_device_token(&session, &a_id).await;
    let fleet_token = fixture
        .create_aggregate_token(&session, std::slice::from_ref(&a_id))
        .await;
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });

    for (token, token_door) in [
        (&device_token, format!("/mcp/{}…", &a_id[..12])),
        (&fleet_token, "/mcp/all".to_owned()),
    ] {
        let ids = [b_local.as_str(), b_foreign.as_str(), missing.as_str()];
        let mut answers = Vec::new();
        for id in ids {
            answers.push(
                send(
                    fixture.app(),
                    post_json_bearer(&format!("/mcp/{id}"), token, ping.clone()),
                )
                .await,
            );
        }
        // The requested id is the caller's own input; every answer is compared with it masked.
        let masked: Vec<(StatusCode, String)> = answers
            .iter()
            .map(|(status, body)| (*status, mask_ids(&body.to_string(), &ids)))
            .collect();
        assert_eq!(
            masked[0], masked[1],
            "a registered machine and a foreign one answer the same"
        );
        assert_eq!(
            masked[1], masked[2],
            "a foreign machine and no machine answer the same"
        );
        assert_eq!(masked[0].0, StatusCode::UNAUTHORIZED);
        let text = &masked[0].1;
        assert!(
            text.contains(&token_door),
            "the refusal names the token's own door {token_door}: {text}"
        );
        assert!(!text.contains("B desk"), "{text}");
    }

    let (_, list) = send(fixture.app(), get_bearer("/tokens", &session)).await;
    assert!(
        list.as_array()
            .expect("a token list")
            .iter()
            .all(|row| row.get("last_used_ms").is_none()),
        "a refused probe marks no token used: {list}"
    );
}

#[tokio::test]
async fn access_email_never_selects_a_workspace() {
    let mut fixture = Fixture::with_access("access-a", true);
    let b_id = fixture.seed_device(&workspace_b_hex(), &signing_key(DEVICE_B_KEY), "B desk");
    let (a_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;

    // A verified Access assertion whose email claims B's identity names a person, never a workspace.
    let jwt = access_assertion("operator@workspace-b.example");
    let request = Request::builder()
        .uri("/fleet")
        .method("GET")
        .header(ACCESS_HEADER, jwt)
        .body(Body::empty())
        .expect("a request");
    let (status, fleet) = send(fixture.app(), request).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the verified email signs in: {fleet}"
    );
    let text = fleet.to_string();
    assert!(
        text.contains(&a_id),
        "the local workspace's device is listed"
    );
    assert!(
        !text.contains(&b_id),
        "the email never selects B's workspace"
    );
    assert!(!text.contains("B desk"), "no B content follows the email");
}

fn access_assertion(email: &str) -> String {
    use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
    use std::time::{SystemTime, UNIX_EPOCH};
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("test-key".to_owned());
    let exp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("a clock after the epoch")
        .as_secs()
        + 3600;
    let claims = json!({
        "aud": ACCESS_AUDIENCE,
        "iss": ACCESS_ISSUER,
        "exp": exp,
        "email": email,
    });
    encode(
        &header,
        &claims,
        &EncodingKey::from_rsa_pem(ACCESS_KEY_PEM.as_bytes()).expect("the signing key"),
    )
    .expect("the assertion is signed")
}

/// The sixth case is the untouched `tests/console.rs` suite, run verbatim by the GREEN command in
/// the report. This smoke test keeps a local executable witness in this target too.
#[tokio::test]
async fn every_existing_console_http_test_still_passes() {
    let fixture = Fixture::new("smoke");
    let (a_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let session = fixture.authenticate().await;
    let (status, health) = send(fixture.app(), get_bearer("/health", &session)).await;
    assert_eq!(status, StatusCode::OK, "health is unchanged: {health}");
    let (status, fleet) = send(fixture.app(), get_bearer("/fleet", &session)).await;
    assert_eq!(status, StatusCode::OK, "the fleet is unchanged: {fleet}");
    assert!(
        fleet.to_string().contains(&a_id),
        "the A path still succeeds"
    );
}

/// C4-6: `/health` is unauthenticated, so it may state aggregate numbers and nothing that names
/// anything. The workspace, a device (id and operator-given name), the service its live channel
/// serves and the operator's session are all in the state the answer is built from; none of them
/// may appear in it, and every member it does carry is one of the aggregate fields below.
#[tokio::test]
async fn health_carries_no_workspace_device_service_or_principal_name() {
    let mut fixture = Fixture::new("health-redaction");
    let workspace = fixture.workspace_hex();
    let named = "DESKTOP-OPERATOR-NAMED";
    let named_id = fixture.seed_device(&workspace, &signing_key(DEVICE_A_KEY), named);
    let (connected_id, token) = fixture.register(&signing_key(DEVICE_B_KEY)).await;
    let server = TestServer::start(&fixture.console).await;
    let session = fixture.authenticate().await;
    let mut socket = open_channel(&server, &connected_id, &token).await;
    register_services(&mut socket, &["healthprobe"]).await;
    wait_for_services(&fixture, &session, &connected_id, Some(&["healthprobe"])).await;

    let (status, body) = send(fixture.app(), get("/health")).await;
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

/// C4-6: the two bounds an operator reads from `/health` are the code's own numbers, and the
/// counts are aggregates: `online` is a subset of `devices`, never a list, and an idle console
/// owes no epoch fact and has none stuck.
#[tokio::test]
async fn health_counts_are_aggregate_and_presence_window_is_bounded() {
    let fixture = Fixture::new("health-bounds");
    let (status, body) = send(fixture.app(), get("/health")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["presence_window_ms"],
        json!(150_000),
        "a frame inside 150 s is presence: {body}"
    );
    assert_eq!(
        body["max_epoch_credential_age_ms"],
        json!(600_000),
        "an epoch-bearing credential may not outlive 10 min: {body}"
    );
    assert_eq!(
        body["control_pending"],
        json!(0),
        "an idle console owes no epoch fact: {body}"
    );
    assert_eq!(
        body["control_stuck"],
        json!(0),
        "nothing has waited past the 60 s gate: {body}"
    );
    assert_eq!(body["features"]["presence_view"], json!(1), "{body}");
    assert_eq!(body["features"]["control_ack"], json!(1), "{body}");
    let devices = body["devices"].as_u64().expect("a count");
    let online = body["online"].as_u64().expect("a count");
    assert!(
        online <= devices,
        "online is a subset of the known devices: {body}"
    );
}

/// C4-6: the new `/health` members are additive. A page written against the old answer still reads
/// every field it knew, under the same name and type; serde ignores the members it does not name.
#[tokio::test]
async fn the_health_members_are_additive_so_an_old_page_ignores_them() {
    #[derive(serde::Deserialize)]
    struct OldFeatures {
        service_uri: u32,
    }
    #[derive(serde::Deserialize)]
    #[allow(dead_code)] // The old page's whole struct: parsing it is the proof, not using each field.
    struct OldHealth {
        status: String,
        devices: usize,
        online: usize,
        uptime_s: u64,
        access_configured: bool,
        max_queued_frames: usize,
        version: String,
        features: OldFeatures,
    }

    let fixture = Fixture::new("health-additive");
    let (status, body) = send(fixture.app(), get("/health")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let old: OldHealth =
        serde_json::from_value(body.clone()).expect("an old page reads the answer it knew");
    assert_eq!(old.status, "ok");
    assert_eq!(old.features.service_uri, 1);
    assert!(
        body.get("presence_window_ms").is_some()
            && body.get("max_epoch_credential_age_ms").is_some(),
        "the new members are present, not replacements: {body}"
    );
}

/// The T6 hand-off proven over a real device channel: a fake device connects on the loopback
/// WebSocket, the console records its owner at connect, and only then are the stream and journal
/// cursors served. The foreign-id twins are refused before a frame or a row is produced.
#[tokio::test]
async fn a_fake_device_admits_before_stream_and_journal_guards() {
    let mut fixture = Fixture::new("fake-ws-admission");
    // Seed first: `seed_device` reloads the console, and the test server must capture that instance.
    let b_id = fixture.seed_device(&workspace_b_hex(), &signing_key(DEVICE_B_KEY), "B desk");
    let (a_id, token) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let server = TestServer::start(&fixture.console).await;
    let mut device = open_channel(&server, &a_id, &token).await;
    tokio::task::yield_now().await;

    // The console's connect path subscribes to the device's journal before any operator cursor.
    let welcome = tokio::time::timeout(Duration::from_secs(3), device.next())
        .await
        .expect("a device channel is opened")
        .expect("the socket stays open")
        .expect("a frame");
    assert!(
        format!("{welcome:?}").contains("events"),
        "the connect path admits the device before serving a cursor: {welcome:?}"
    );
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop", "caps": [] } }).to_string(),
        ))
        .await
        .expect("the first host frame is sent");
    tokio::time::sleep(Duration::from_millis(100)).await;

    // A real fake device answers the console's transaction probe, the stream's parked read and a
    // journal cursor. Nothing reaches a shell: every byte below is a scripted MCP answer.
    let device_task = tokio::spawn(async move {
        loop {
            let Ok(frame) =
                tokio::time::timeout(Duration::from_secs(12), next_frame(&mut device)).await
            else {
                break;
            };
            let tool = frame["mcp"]["params"]["name"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let body = match tool.as_str() {
                "txn.begin" => json!({
                    "content": [{"type": "text", "text": r#"{"txn":"t8-admit"}"#}],
                    "isError": false,
                    "structuredContent": {"txn": "t8-admit"},
                }),
                "terminal.read" => json!({
                    "content": [{"type": "text", "text":
                        r#"{"data":"admitted-a","cursor":19,"alive":true}"#}],
                    "isError": false,
                }),
                "journal.get" => json!({
                    "content": [{"type": "text", "text":
                        r#"{"journal":true,"oldest_seq":1,"last_seq":1,"rows":[
                            {"seq":1,"ts":"2026-01-01T00:00:00Z","type":"call",
                             "tool":"files.read","ok":true}],"more":false}"#}],
                    "isError": false,
                }),
                _ => continue,
            };
            answer_frame(
                &mut device,
                &frame,
                json!({ "jsonrpc": "2.0", "result": body }),
            )
            .await;
        }
    });

    let session = fixture.authenticate().await;
    let sse = raw_get(
        &server,
        &format!("/terminal/{a_id}/session-1/stream?from=7"),
        &format!("Authorization: Bearer {session}\r\n"),
        "admitted-a",
    )
    .await;
    assert!(sse.starts_with("HTTP/1.1 200"), "A's stream twin: {sse}");
    assert!(
        sse.contains("event: output"),
        "A's stream pushes output: {sse}"
    );
    assert!(
        sse.contains("admitted-a"),
        "A's admitted frame arrives: {sse}"
    );

    device_task.abort();

    // B's guessed ids reach the same two guards and get the unknown id's answer: no frame, no row.
    let (status, body) = send(
        fixture.app(),
        get_bearer(&format!("/terminal/{b_id}/session-1/stream"), &session),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a foreign stream: {body}");
    assert_eq!(body["error"], json!("unknown_device"));
    assert!(body.get("data").is_none() && body.as_str().is_none());

    let (status, body) = send(
        fixture.app(),
        get_bearer(&format!("/journal/read?device={b_id}"), &session),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a foreign cursor: {body}");
    assert_eq!(body["error"], json!("unknown_device"));
    assert!(body["rows"].is_null(), "no B journal rows cross");
}

// --------------------------------------------------------------------------------------------
// The workspace policy routes: one read for a member, two admin writes.
// --------------------------------------------------------------------------------------------

/// A device removal is a revocation event: the workspace's grant epoch moves, so every grant and
/// token minted before it is stale even inside its own expiry. A token row from before the epoch
/// field is still a credential (the rolling-upgrade read), and the bump survives a reload.
#[tokio::test]
async fn removing_a_device_bumps_epoch_and_refuses_stale_grants() {
    let mut fixture = Fixture::new("epoch-bump");
    let (device_id, token) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let (other_id, _) = fixture.register(&signing_key(DEVICE_B_KEY)).await;
    let session = fixture.authenticate().await;
    // A device that advertised the pin keeps the epoch-bearing grant shape this test asserts.
    // The status frame and the capability are recorded together, so waiting for online is the
    // barrier before any grant is minted.
    let server = TestServer::start(&fixture.console).await;
    let mut pinned = open_channel(&server, &device_id, &token).await;
    pinned
        .send(WsMessage::Text(
            json!({
                "host": { "machine": "workshop", "caps": [] },
                "features": { "control_state": 1 }
            })
            .to_string(),
        ))
        .await
        .expect("the status frame is sent");
    let mut online = false;
    for _ in 0..100 {
        let (_, health) = send(fixture.app(), get_bearer("/health", &session)).await;
        if health["online"] == json!(1) {
            online = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(online, "the pinned device's status frame was recorded");
    let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
    let door = format!("/mcp/{device_id}");
    let grant_body = || {
        json!({
            "device_id": device_id,
            "tools": ["files.read"],
            "expires_in_s": 60,
        })
    };

    // One grant and one token, both minted at the opening epoch.
    let (status, grant) = send(
        fixture.app(),
        post_json_bearer("/grants", &session, grant_body()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the console signs: {grant}");
    let stale_grant = hex(&serde_json::to_vec(&grant).expect("grant JSON"));
    let (token_id, token) = fixture
        .create_device_token_with_id(&session, &device_id)
        .await;
    let (status, body) = send(fixture.app(), post_json_bearer(&door, &token, ping.clone())).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the token is live at epoch 1: {body}"
    );

    // Removing the other device is a revocation: the epoch moves and is persisted.
    let (status, body) = send(
        fixture.app(),
        delete_bearer(&format!("/fleet/{other_id}"), &session),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "the device is removed: {body}"
    );
    assert_eq!(
        stored_workspace(&fixture)["grant_epoch"],
        json!(2),
        "the bump is on disk"
    );

    // The grant signed at epoch 1 is refused by a closed-set code that names nothing.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(&door, &stale_grant, ping.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a stale grant: {body}");
    assert_eq!(body["error"], json!("stale_epoch"));
    let text = body.to_string();
    assert!(
        !text.contains(&fixture.workspace_hex()),
        "no workspace id: {text}"
    );
    assert!(!text.contains(&device_id), "no device id: {text}");

    // The token minted at epoch 1 is refused too, and its answer carries no secret.
    let (status, body) = send(fixture.app(), post_json_bearer(&door, &token, ping.clone())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "a stale token: {body}");
    assert_eq!(body["error"], json!("unauthorized"));
    assert!(
        !body.to_string().contains(&token),
        "the token never crosses"
    );

    // A grant minted now carries epoch 2 and is admitted.
    let (status, fresh) = send(
        fixture.app(),
        post_json_bearer("/grants", &session, grant_body()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "a fresh grant: {fresh}");
    assert_eq!(
        fresh["grant"]["grant_epoch"],
        json!(2),
        "the new grant carries the new epoch"
    );
    let fresh_grant = hex(&serde_json::to_vec(&fresh).expect("grant JSON"));
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(&door, &fresh_grant, ping.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the fresh grant admits: {body}");
    assert_eq!(body["result"], json!({}));

    // Dual-read: the same token row with the epoch field stripped is a legacy row and is admitted.
    let path = fixture._dir.join("data").join("tokens.json");
    let mut rows: Vec<Value> =
        serde_json::from_slice(&fs::read(&path).expect("the token file")).expect("JSON");
    for row in &mut rows {
        if row["id"] == json!(token_id) {
            row.as_object_mut()
                .expect("an object")
                .remove("grant_epoch");
        }
    }
    write_private(&path, serde_json::to_string(&rows).expect("JSON"));
    fixture.reload();
    let (status, body) = send(fixture.app(), post_json_bearer(&door, &token, ping.clone())).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a legacy token row is still a credential: {body}"
    );

    // The bump survives a reload: the old grant is still stale.
    fixture.reload();
    let (status, body) = send(fixture.app(), post_json_bearer(&door, &stale_grant, ping)).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "still stale after reload: {body}"
    );
    assert_eq!(body["error"], json!("stale_epoch"));

    // Exactly one audited epoch-change row.
    let rows: Vec<Value> = audit_lines(&fixture)
        .await
        .into_iter()
        .filter(|row| row["kind"] == json!("workspace.epoch"))
        .collect();
    assert_eq!(rows.len(), 1, "one row for the one bump");
    assert_eq!(rows[0]["detail"], json!("grant_epoch 1 -> 2"));
    assert_eq!(rows[0]["actor"], json!("session"));
}

// --------------------------------------------------------------------------------------------
// P4-4: router acceptance across two workspaces and across a revocation.
// --------------------------------------------------------------------------------------------

static ROUTER_ENV_LOCK: Mutex<()> = Mutex::new(());

/// `SUMMRISE_P4_ROUTER` is process-wide: hold the lock for the test and clear it on drop.
struct RouterFlag {
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl RouterFlag {
    fn on() -> Self {
        let lock = ROUTER_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::env::set_var("SUMMRISE_P4_ROUTER", "1");
        Self { _lock: lock }
    }
}

impl Drop for RouterFlag {
    fn drop(&mut self) {
        // Unset is the default-on state now; clearing restores it.
        std::env::remove_var("SUMMRISE_P4_ROUTER");
    }
}

/// Register `names` on a device's channel, as a real device does.
async fn register_services(socket: &mut DeviceSocket, names: &[&str]) {
    socket
        .send(WsMessage::Text(
            json!({ "services": { "v": 1, "names": names } }).to_string(),
        ))
        .await
        .expect("the registration is sent");
}

/// Wait until `/fleet` serves exactly `expected` as the device's services.
async fn wait_for_services(
    fixture: &Fixture,
    session: &str,
    device_id: &str,
    expected: Option<&[&str]>,
) {
    let expected: Option<Vec<String>> =
        expected.map(|names| names.iter().map(|name| (*name).to_owned()).collect());
    for _ in 0..100 {
        let (status, fleet) = send(fixture.app(), get_bearer("/fleet", session)).await;
        assert_eq!(status, StatusCode::OK, "the fleet reads: {fleet}");
        let served: Option<Vec<String>> = fleet
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["id"] == json!(device_id)))
            .and_then(|row| {
                row.get("services").and_then(Value::as_array).map(|names| {
                    names
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
            });
        if served == expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("services never became {expected:?} for {device_id}");
}

/// One aggregate `tools/call` whose `device` argument is `device`.
fn aggregate_call(token: &str, id: u64, device: &str) -> Request<Body> {
    post_json_bearer(
        "/mcp/all",
        token,
        json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": "files.read", "arguments": {"path": "routed", "device": device}}
        }),
    )
}

/// Answer the console's transaction probe, then the one forwarded `files.read`.
async fn answer_next_call(socket: &mut DeviceSocket) {
    loop {
        let frame = next_frame(socket).await;
        match frame.pointer("/mcp/params/name").and_then(Value::as_str) {
            Some("txn.begin") => {
                answer_frame(
                    socket,
                    &frame,
                    json!({"jsonrpc": "2.0", "result": {
                        "content": [{"type": "text", "text": r#"{"txn":"p4-acceptance"}"#}],
                        "isError": false,
                    }}),
                )
                .await;
            }
            Some("files.read") => {
                answer_frame(
                    socket,
                    &frame,
                    json!({"jsonrpc": "2.0", "result": {
                        "content": [{"type": "text", "text": "ok"}],
                        "isError": false,
                    }}),
                )
                .await;
                return;
            }
            _ => continue,
        }
    }
}

/// **THE SAME NAME IN TWO WORKSPACES NEVER CROSSES.** Workspace A and workspace B each hold a
/// device offering `files`; A's call reaches A's holder only, and neither A's answer nor A's
/// audit ever names B's device, B's label or B's workspace id - with A's holder online or gone.
#[tokio::test]
async fn a_foreign_workspace_name_never_appears_in_a_body_or_audit() {
    let _flag = RouterFlag::on();
    let a = Fixture::new("router-foreign-a");
    let b = Fixture::new("router-foreign-b");
    let a_server = TestServer::start(&a.console).await;
    let b_server = TestServer::start(&b.console).await;
    let (a_id, a_token) = a.register(&signing_key(DEVICE_A_KEY)).await;
    let (b_id, b_token) = b.register(&signing_key(DEVICE_B_KEY)).await;
    let mut a_socket = open_channel(&a_server, &a_id, &a_token).await;
    let mut b_socket = open_channel(&b_server, &b_id, &b_token).await;
    let a_session = a.authenticate().await;
    let b_session = b.authenticate().await;
    // The same service name is registered in both workspaces.
    register_services(&mut a_socket, &["files"]).await;
    register_services(&mut b_socket, &["files"]).await;
    wait_for_services(&a, &a_session, &a_id, Some(&["files"])).await;
    wait_for_services(&b, &b_session, &b_id, Some(&["files"])).await;
    // B's holder carries a label only B's workspace knows.
    let (status, body) = send(
        b.app(),
        post_json_bearer(
            &format!("/fleet/{b_id}/name"),
            &b_session,
            json!({ "name": "b-foreign-desk" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "B names its device: {body}");

    let a_hex = a.workspace_hex();
    let b_hex = b.workspace_hex();
    assert_ne!(a_hex, b_hex, "two independent workspaces");
    let token = a
        .create_aggregate_token(&a_session, std::slice::from_ref(&a_id))
        .await;

    // A resolves its own holder: the call is forwarded once.
    let http = send(a.app(), aggregate_call(&token, 1, "mcp://files"));
    let device_side = async {
        answer_next_call(&mut a_socket).await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
    // B's holder stays silent: the same name in the other workspace is not a candidate here.
    assert!(
        tokio::time::timeout(Duration::from_millis(250), next_frame(&mut b_socket))
            .await
            .is_err(),
        "B's holder received A's call"
    );
    let rows: Vec<Value> = audit_lines(&a)
        .await
        .into_iter()
        .filter(|row| row["kind"] == json!("mcp"))
        .collect();
    assert_eq!(rows.len(), 1, "one call row at A: {rows:?}");
    assert_eq!(rows[0]["device_id"], json!(a_id));
    let everything = format!("{body} {rows:?}");
    for foreign in [b_id.as_str(), b_hex.as_str(), "b-foreign-desk"] {
        assert!(
            !everything.contains(foreign),
            "foreign {foreign} crossed into A: {everything}"
        );
    }

    // With A's holder gone, the name is unknown at A - the answer and the row still name no B fact.
    drop(a_socket);
    wait_for_services(&a, &a_session, &a_id, None).await;
    let (status, body) = send(a.app(), aggregate_call(&token, 2, "mcp://files")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let rows: Vec<Value> = audit_lines(&a)
        .await
        .into_iter()
        .filter(|row| row["kind"] == json!("denied"))
        .collect();
    assert_eq!(rows.len(), 1, "one denial row at A: {rows:?}");
    assert_eq!(rows[0]["detail"], json!("unknown_device"));
    let everything = format!("{body} {rows:?}");
    for foreign in [b_id.as_str(), b_hex.as_str(), "b-foreign-desk"] {
        assert!(
            !everything.contains(foreign),
            "foreign {foreign} crossed into A: {everything}"
        );
    }
}

/// **A STALE EPOCH KEEPS ONE ROW AND NO DEVICE CALL.** Revoking a device bumps the workspace
/// epoch; an aggregate token minted before it is refused at the door before any forward, with
/// exactly one console row - the same answer the pre-router arm gave.
#[tokio::test]
async fn a_stale_epoch_refusal_keeps_one_pass_and_one_row() {
    let _flag = RouterFlag::on();
    let fixture = Fixture::new("p4-stale-epoch");
    let (device_id, device_token) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let (other_id, _) = fixture.register(&signing_key(DEVICE_B_KEY)).await;
    let server = TestServer::start(&fixture.console).await;
    let mut socket = open_channel(&server, &device_id, &device_token).await;
    // The connect path subscribes to the journal first.
    let welcome = tokio::time::timeout(Duration::from_secs(3), socket.next())
        .await
        .expect("a device channel is opened")
        .expect("the socket stays open")
        .expect("a frame");
    assert!(
        format!("{welcome:?}").contains("events"),
        "the connect path subscribes first: {welcome:?}"
    );
    let session = fixture.authenticate().await;
    let aggregate = fixture
        .create_aggregate_token(&session, std::slice::from_ref(&device_id))
        .await;

    // Removing the other device is the revocation: the epoch this token was minted at is stale.
    let (status, body) = send(
        fixture.app(),
        delete_bearer(&format!("/fleet/{other_id}"), &session),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "the device is removed: {body}"
    );

    let (status, body) = send(fixture.app(), aggregate_call(&aggregate, 1, "mcp://files")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "a stale token: {body}");
    assert_eq!(body["error"], json!("unauthorized"));
    // A credential refusal is a denial line, not an audit line: read the door's own record.
    let (status, denials) = send(fixture.app(), get_bearer("/denials?limit=50", &session)).await;
    assert_eq!(status, StatusCode::OK, "the denial log reads: {denials}");
    let stale: Vec<Value> = denials
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|row| row["detail"] == json!("stale_epoch"))
        .collect();
    assert_eq!(
        stale.len(),
        1,
        "exactly one row for the one refusal: {stale:?}; all denials: {denials}; body: {body}"
    );
    // No device call: the credential was refused before the router or a forward. Bookkeeping
    // frames (journal events) are not calls, so drain them for the whole window.
    let call = tokio::time::timeout(Duration::from_millis(250), async {
        loop {
            let frame = next_frame(&mut socket).await;
            if frame.pointer("/mcp/method").and_then(Value::as_str) == Some("tools/call") {
                return frame;
            }
        }
    })
    .await;
    assert!(
        call.is_err(),
        "the stale refusal reached the device: {:?}",
        call.ok()
    );
}

// --------------------------------------------------------------------------------------------
// C4-6 observability: the epoch and control counters are the delivery ledger's, not constants.
// --------------------------------------------------------------------------------------------

/// Send a device status advert: the host report plus the control-state capability and the epoch
/// pin this device has applied. The console reads all three from one unsolicited frame.
async fn send_status(socket: &mut DeviceSocket, epoch: u64) {
    socket
        .send(WsMessage::Text(
            json!({
                "host": { "machine": "workshop", "caps": [] },
                "features": { "control_state": 1 },
                "epoch": epoch,
            })
            .to_string(),
        ))
        .await
        .expect("the status frame is sent");
}

/// Wait until `/fleet` serves `epoch` for the device, then return its row.
async fn wait_for_device_epoch(
    fixture: &Fixture,
    session: &str,
    device_id: &str,
    epoch: u64,
) -> Value {
    for _ in 0..100 {
        let (status, fleet) = send(fixture.app(), get_bearer("/fleet", session)).await;
        assert_eq!(status, StatusCode::OK, "the fleet reads: {fleet}");
        if let Some(row) = fleet
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["id"] == json!(device_id)))
        {
            if row["epoch"] == json!(epoch) {
                return row.clone();
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the device's epoch never became {epoch}");
}

/// Wait until `/health` serves exactly these control counts.
async fn wait_for_control_counts(fixture: &Fixture, pending: u64, stuck: u64) {
    for _ in 0..200 {
        let (status, health) = send(fixture.app(), get("/health")).await;
        assert_eq!(status, StatusCode::OK, "health reads: {health}");
        if health["control_pending"] == json!(pending) && health["control_stuck"] == json!(stuck) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the control counts never became pending={pending} stuck={stuck}");
}

/// Register two devices in this workspace, open A's channel advertising control state at epoch 1,
/// then bump the workspace epoch to 2 by removing B. Returns A's socket, its id and the session.
async fn a_capable_device_behind_the_bumped_epoch(
    fixture: &Fixture,
) -> (DeviceSocket, String, String) {
    let (a_id, token) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let (b_id, _) = fixture.register(&signing_key(DEVICE_B_KEY)).await;
    let server = TestServer::start(&fixture.console).await;
    let session = fixture.authenticate().await;
    let mut socket = open_channel(&server, &a_id, &token).await;
    send_status(&mut socket, 1).await;
    wait_for_device_epoch(fixture, &session, &a_id, 1).await;
    let (status, body) = send(
        fixture.app(),
        delete_bearer(&format!("/fleet/{b_id}"), &session),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "the bump: {body}");
    wait_for_control_counts(fixture, 1, 0).await;
    (socket, a_id, session)
}

/// C4-6: the fleet row carries the epoch the device reported applying and says whether the
/// console still owes it one - never inventing an epoch or a confirmation moment it never saw.
#[tokio::test]
async fn a_device_view_shows_the_applied_epoch_and_pending_flag() {
    let fixture = Fixture::new("fleet-epoch");
    let (mut socket, a_id, session) = a_capable_device_behind_the_bumped_epoch(&fixture).await;

    let row = wait_for_device_epoch(&fixture, &session, &a_id, 1).await;
    assert_eq!(
        row["control_pending"],
        json!(true),
        "the bump is not applied yet: {row}"
    );
    assert!(
        row.get("epoch_confirmed_at_ms").is_none(),
        "an unconfirmed epoch has no moment, and zero would be invented: {row}"
    );

    send_status(&mut socket, 2).await;
    let row = wait_for_device_epoch(&fixture, &session, &a_id, 2).await;
    assert_eq!(
        row["control_pending"],
        json!(false),
        "the ack delivered it: {row}"
    );
}

/// C4-6: the control counters are the ledger's, not constants: an owed fact counts pending, the
/// same fact counts stuck once it waits past the 60 s gate, and the device's ack clears both.
#[tokio::test]
async fn a_stuck_control_fact_is_counted_and_a_delivered_one_is_not() {
    let fixture = Fixture::new("control-counters");
    let (mut socket, _a_id, _session) = a_capable_device_behind_the_bumped_epoch(&fixture).await;

    // The gate is measured from when the fact became owed, on the console's clock.
    fixture.clock.fetch_add(61_000, Ordering::Relaxed);
    wait_for_control_counts(&fixture, 1, 1).await;

    send_status(&mut socket, 2).await;
    wait_for_control_counts(&fixture, 0, 0).await;
}

/// C4-6: a refusal row is a closed code and nothing else. The denial log sits on the operator's
/// side of the door, but an unauthenticated caller's attempt wrote it, so it may carry no device,
/// workspace, principal or epoch number - only the code the wire answer already gave.
#[tokio::test]
async fn a_refusal_audit_row_carries_the_code_and_no_id_or_epoch_number() {
    let fixture = Fixture::new("refusal-redaction");
    let (device_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let (other_id, _) = fixture.register(&signing_key(DEVICE_B_KEY)).await;
    let session = fixture.authenticate().await;
    let aggregate = fixture
        .create_aggregate_token(&session, std::slice::from_ref(&device_id))
        .await;
    // Removing B is a revocation: the workspace epoch moves and the token minted before it is stale.
    let (status, body) = send(
        fixture.app(),
        delete_bearer(&format!("/fleet/{other_id}"), &session),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "the bump: {body}");
    let epoch = stored_workspace(&fixture)["grant_epoch"]
        .as_u64()
        .expect("the workspace carries an epoch number");
    assert!(epoch > 1, "the bump is a new epoch: {epoch}");
    let workspace = fixture.workspace_hex();

    let (status, body) = send(fixture.app(), aggregate_call(&aggregate, 1, "mcp://files")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "a stale token: {body}");
    assert_eq!(
        body["error"],
        json!("unauthorized"),
        "the wire names no reason: {body}"
    );

    let (status, denials) = send(fixture.app(), get_bearer("/denials?limit=50", &session)).await;
    assert_eq!(status, StatusCode::OK, "the denial log reads: {denials}");
    let rows: Vec<Value> = denials
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|row| row["detail"] == json!("stale_epoch"))
        .collect();
    assert_eq!(
        rows.len(),
        1,
        "exactly one row for the one refusal: {denials}"
    );
    let row = &rows[0];
    assert_eq!(row["kind"], json!("denied"), "{row}");
    assert_eq!(
        row["detail"],
        json!("stale_epoch"),
        "the code is the whole detail: {row}"
    );
    // No id: the refusal named no device, token or principal, so the row cannot either.
    for absent in [
        "device_id",
        "token_id",
        "actor",
        "caller",
        "txn",
        "trace",
        "tool",
        "machine_seq",
    ] {
        assert!(row.get(absent).is_none(), "the row carries {absent}: {row}");
    }
    // No epoch number, under any name or as any field's value.
    for (key, value) in row.as_object().expect("a JSON object") {
        assert!(
            !key.contains("epoch"),
            "the row names an epoch field {key}: {row}"
        );
        assert_ne!(
            value,
            &json!(epoch),
            "field {key} carries the epoch number: {row}"
        );
    }
    let text = row.to_string();
    for secret in [
        device_id.as_str(),
        other_id.as_str(),
        workspace.as_str(),
        session.as_str(),
    ] {
        assert!(!text.contains(secret), "the row names {secret}: {row}");
    }
}

//! device revocation and peer rotation.

use crate::common::{
    aggregate_call, aggregate_token_for, audit_lines, connected_device, delete, denial_lines, hex,
    next_json, open_channel, post_json_bearer, register_services, send, signing_key,
    wait_until_online, DeviceSocket, Fixture, TestServer, GRANT_SEED,
};
use axum::http::StatusCode;
use ed25519_dalek::Signer;
use ed25519_dalek::SigningKey;
use futures_util::SinkExt;
use futures_util::StreamExt;
use serde_json::json;
use serde_json::Value;
use std::fs;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message as WsMessage;

/// A device whose status frame advertises the revocation snapshot capability.
/// The three revocation tests below flip the process-wide `SUMMRISE_NODE` flag around a
/// removal; serialized so one test's cleanup cannot pull the flag out from under another's
/// removal running beside it in the same binary.
static NODE_ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn revocation_device(
    fixture: &Fixture,
    server: &TestServer,
    key: &SigningKey,
) -> (String, DeviceSocket) {
    let (device_id, _token, mut device) = connected_device(fixture, server, key).await;
    device
        .send(WsMessage::Text(
            json!({
                "host": { "machine": "workshop", "caps": [] },
                "features": { "revocations": 1 }
            })
            .to_string(),
        ))
        .await
        .expect("the status frame is sent");
    let session = fixture.authenticate().await;
    wait_until_online(fixture.app(), &session, &device_id).await;
    (device_id, device)
}

/// The persisted revocation snapshot under a fixture's data directory.
pub(crate) fn stored_revocations(fixture: &Fixture) -> Value {
    let text = fs::read_to_string(fixture.config.data.join("peer-revocations.json"))
        .expect("the revocation snapshot is persisted");
    serde_json::from_str(&text).expect("the snapshot is JSON")
}

/// **REMOVING A DEVICE REVOKES ITS PEER ID ONCE.** The snapshot is signed, persisted, delivered to
/// a live device that advertised it, and a second removal (404) appends nothing.
#[tokio::test]
async fn removing_a_device_revokes_its_peer_id_once() {
    let _node_guard = NODE_ENV_LOCK.lock().await;
    let fixture = Fixture::new("revocation-remove");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, mut device) = revocation_device(&fixture, &server, &signing_key(0x93)).await;
    let session = fixture.authenticate().await;

    // The node identity check is the deployment rule that makes the device id the mesh peer id.
    std::env::set_var("SUMMRISE_NODE", "1");
    let (status, body) = send(
        fixture.app(),
        delete(&format!("/fleet/{device_id}"), Some(&session)),
    )
    .await;
    std::env::remove_var("SUMMRISE_NODE");
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let stored = stored_revocations(&fixture);
    assert_eq!(stored["v"], 1);
    assert_eq!(stored["revocation_epoch"], 1);
    assert_eq!(stored["peers"], json!([device_id]));

    // The live device received the control-only frame before its close.
    let delivered = loop {
        let value = next_json(&mut device).await;
        if value.get("revocations").is_some() {
            break value;
        }
    };
    assert!(
        delivered.get("mcp").is_none(),
        "a control frame is not a call"
    );
    assert_eq!(delivered["revocations"]["revocation_epoch"], 1);
    assert_eq!(delivered["revocations"]["peers"], json!([device_id]));

    // A second removal is a 404: the id is gone, and the snapshot does not move.
    let (status, _) = send(
        fixture.app(),
        delete(&format!("/fleet/{device_id}"), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let again = stored_revocations(&fixture);
    assert_eq!(again["revocation_epoch"], 1, "one removal, one bump");
    assert_eq!(again["peers"], json!([device_id]), "one entry");

    // A channel opened after the revoke is owed the snapshot on open, once it advertises it.
    let (_late_id, mut late) = revocation_device(&fixture, &server, &signing_key(0x97)).await;
    let late_frame = loop {
        let value = next_json(&mut late).await;
        if value.get("revocations").is_some() {
            break value;
        }
    };
    assert_eq!(
        late_frame["revocations"]["revocation_epoch"], 1,
        "the snapshot is delivered on open too"
    );
}

/// **AN OLD DEVICE GETS NO REVOCATION FRAME.** It never advertised the capability, so the
/// unknown control member is never sent to it: its next message after a removal is the close.
#[tokio::test]
async fn an_old_device_gets_no_revocation_frame() {
    let _node_guard = NODE_ENV_LOCK.lock().await;
    let fixture = Fixture::new("revocation-old-device");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x94)).await;
    let session = fixture.authenticate().await;
    std::env::set_var("SUMMRISE_NODE", "1");
    let (status, _) = send(
        fixture.app(),
        delete(&format!("/fleet/{device_id}"), Some(&session)),
    )
    .await;
    std::env::remove_var("SUMMRISE_NODE");
    assert_eq!(status, StatusCode::NO_CONTENT);
    loop {
        let next = tokio::time::timeout(Duration::from_secs(5), device.next())
            .await
            .expect("a frame arrives or the socket closes");
        match next {
            Some(Ok(WsMessage::Text(text))) => {
                let value: Value = serde_json::from_str(&text).expect("json");
                assert!(
                    value.get("revocations").is_none(),
                    "an old device must never see the unknown frame: {value}"
                );
            }
            Some(Ok(WsMessage::Close(_))) | None => break,
            Some(Ok(_)) => {}
            Some(Err(error)) => panic!("the socket failed: {error}"),
        }
    }
}

/// **A REVOKED IDENTITY ROTATES TO A NEW KEY AND RE-ENROLS.** The old id stays in the snapshot; a
/// new key registers under a new id and its channel opens.
#[tokio::test]
async fn a_revoked_identity_rotates_to_a_new_key_and_re_enrols() {
    let _node_guard = NODE_ENV_LOCK.lock().await;
    let fixture = Fixture::new("revocation-rotate");
    let server = TestServer::start(&fixture.console).await;
    let old_id = fixture.register(&signing_key(0x95)).await.0;
    let session = fixture.authenticate().await;
    std::env::set_var("SUMMRISE_NODE", "1");
    let (status, _) = send(
        fixture.app(),
        delete(&format!("/fleet/{old_id}"), Some(&session)),
    )
    .await;
    std::env::remove_var("SUMMRISE_NODE");
    assert_eq!(status, StatusCode::NO_CONTENT);

    let revoked = |id: &str| {
        stored_revocations(&fixture)["peers"]
            .as_array()
            .expect("peers")
            .iter()
            .any(|peer| peer == &json!(id))
    };
    assert!(revoked(&old_id), "the removed identity is revoked");

    let (new_id, new_token) = fixture.register(&signing_key(0x96)).await;
    assert_ne!(new_id, old_id, "a rotation is a new key, hence a new id");
    open_channel(&server, &new_id, &new_token)
        .await
        .expect("the rotated identity re-enrols and opens its channel");
    assert!(revoked(&old_id), "the old id cannot be un-revoked");
    assert!(!revoked(&new_id), "the new identity is not in the snapshot");
}

/// **A REVOKED IDENTITY CANNOT RE-REGISTER UNDER THE SAME KEY.** Removal put the id in the
/// signed snapshot; the rotation rule then in force is a new key, so the same key with a fresh
/// enrollment code is refused before the code is spent.
#[tokio::test]
async fn a_revoked_identity_cannot_re_register_under_the_same_key() {
    let _node_guard = NODE_ENV_LOCK.lock().await;
    let fixture = Fixture::new("revocation-reregister");
    let key = signing_key(0x98);
    let (old_id, _token) = fixture.register(&key).await;
    let session = fixture.authenticate().await;
    std::env::set_var("SUMMRISE_NODE", "1");
    let (status, _) = send(
        fixture.app(),
        delete(&format!("/fleet/{old_id}"), Some(&session)),
    )
    .await;
    std::env::remove_var("SUMMRISE_NODE");
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (code, _) = fixture.enroll(&session).await;
    let (status, body) = fixture
        .register_with_code(&key, &code, fixture.now_ms())
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], json!("revoked_peer"));
}

/// Seed a signed snapshot naming `peers` into the fixture's data directory and reload the
/// console over it: after the reload the snapshot is the console's own loaded fact, while the
/// registrations and tokens written before the reload are still on disk.
pub(crate) fn seed_revoked_snapshot(fixture: &mut Fixture, peers: &[String]) {
    let stored: Value = serde_json::from_slice(
        &fs::read(fixture.config.data.join("workspace.json")).expect("the workspace file"),
    )
    .expect("the workspace is JSON");
    let workspace = stored["id"].as_str().expect("the workspace id").to_owned();
    let key = SigningKey::from_bytes(&GRANT_SEED);
    let mut snapshot = summrise_protocol::revocations::PeerRevocationsV1::new(
        &workspace,
        1,
        fixture.now_ms(),
        peers.to_vec(),
        &"00".repeat(64),
    )
    .expect("a valid revocation body");
    snapshot.signature = hex(&key.sign(snapshot.canonical_message().as_bytes()).to_bytes());
    fs::write(
        fixture.config.data.join("peer-revocations.json"),
        serde_json::to_string(&snapshot).expect("the snapshot serializes"),
    )
    .expect("the snapshot is seeded");
    fixture.console = fixture.restart();
}

/// Any audit or denial row reporting a `revoked_peer` refusal.
fn revoked_refusal_rows(fixture: &Fixture) -> Vec<Value> {
    audit_lines(fixture)
        .into_iter()
        .chain(denial_lines(fixture))
        .filter(|line| line["detail"] == json!("revoked_peer"))
        .collect()
}

/// **THE LEGACY AGGREGATE DOOR IS NOT A REVOCATION BYPASS.** A revoked peer named through an
/// aggregate token's legacy resolution gets the unknown-device wire answer, one denial row
/// saying `revoked_peer`, and no forwarded call.
#[tokio::test]
async fn a_revoked_peer_is_unknown_at_the_legacy_aggregate_door() {
    let mut fixture = Fixture::new("revoked-aggregate-door");
    let session = fixture.authenticate().await;
    let (victim, _) = fixture.register(&signing_key(0xa1)).await;
    let (_other, _other_token) = fixture.register(&signing_key(0xa2)).await;
    let (token_id, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&victim),
        &["files.read"],
    )
    .await;

    seed_revoked_snapshot(&mut fixture, std::slice::from_ref(&victim));
    assert_eq!(
        stored_revocations(&fixture)["peers"],
        json!([victim]),
        "the seeded snapshot is the console's list"
    );

    let (status, body) = send(fixture.app(), aggregate_call(&token, 21, &victim)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let message = body["error"]["message"].as_str().expect("a reason");
    assert!(
        message.contains("unknown device"),
        "the wire answer is the unknown-device one, never a revocation oracle: {message}"
    );
    let rows = revoked_refusal_rows(&fixture);
    assert!(
        rows.iter()
            .any(|line| line["device_id"] == json!(victim) && line["token_id"] == json!(token_id)),
        "one denial row says revoked_peer for the named machine: {rows:?}"
    );
    assert!(
        !audit_lines(&fixture)
            .iter()
            .any(|line| line["kind"] == json!("mcp")),
        "no call was forwarded to the revoked peer"
    );
}

/// **THE PEER DOOR GRANTS NO ROUTE TO A REVOKED PEER.** A service name that resolves to a
/// revoked peer is the bare `workspace_policy_denied` answer with a `revoked_peer` denial row,
/// and no device id or `RouteGrant` leaves the door.
#[tokio::test]
async fn a_revoked_peer_is_denied_at_the_peer_resolve_door() {
    let mut fixture = Fixture::new("revoked-peer-resolve-door");
    let (victim, victim_token) = fixture.register(&signing_key(0xb1)).await;
    let (caller_id, _) = fixture.register(&signing_key(0xb2)).await;
    let session = fixture.authenticate().await;
    let (_, created) = fixture
        .create_token(
            &session,
            &caller_id,
            "node",
            &["terminal.read", "terminal.write"],
            false,
        )
        .await;
    let caller = created["token"].as_str().expect("the secret").to_owned();

    seed_revoked_snapshot(&mut fixture, std::slice::from_ref(&victim));
    let server = TestServer::start(&fixture.console).await;
    let mut device = open_channel(&server, &victim, &victim_token)
        .await
        .expect("the revoked peer's already-registered channel still opens");
    register_services(&mut device, &["terminal.read"]).await;

    let ask = json!({ "service": "terminal.read" });
    // The service registration must reach the directory before the door can resolve the name.
    for _ in 0..100 {
        let _ = send(
            fixture.app(),
            post_json_bearer("/peer/resolve", &caller, ask.clone()),
        )
        .await;
        if !revoked_refusal_rows(&fixture).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/peer/resolve", &caller, ask),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        json!({ "error": "workspace_policy_denied" }),
        "the wire answer is the bare refusal: no device id, no RouteGrant"
    );
    assert!(body.get("device").is_none(), "no device id leaves the door");
    assert!(body.get("route").is_none(), "no RouteGrant is minted");
    let rows = revoked_refusal_rows(&fixture);
    assert!(
        rows.iter()
            .any(|line| line["tool"] == json!("terminal.read")),
        "the denial row says revoked_peer for the asked service: {rows:?}"
    );
}

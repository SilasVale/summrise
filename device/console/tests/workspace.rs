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
use summrise_console::{AccessConfig, Config, Console, OpsPolicy};
use tokio_tungstenite::tungstenite::Message as WsMessage;

#[path = "../src/http/workspace_test_support.rs"]
mod workspace_test_support;
use workspace_test_support::*;

fn delete_bearer(uri: &str, session: &str) -> Request<Body> {
    Request::builder()
        .uri(uri)
        .method("DELETE")
        .header(header::AUTHORIZATION, format!("Bearer {session}"))
        .body(Body::empty())
        .expect("a request")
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

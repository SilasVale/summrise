//! the mesh broker view and the signed peer door.

use crate::common::{
    audit_lines, fleet_row, get, post_json_bearer, present_device, register_services, send,
    signing_key, wait_until_offline, Fixture, TestServer, GRANT_SEED,
};
use axum::http::StatusCode;
use ed25519_dalek::SigningKey;
use serde_json::json;
use serde_json::Value;
use std::fs;
use std::sync::Mutex;
use std::time::Duration;

/// A real mesh broker on an ephemeral loopback port, for the readiness route.
struct TestBroker {
    url: String,
}

async fn start_broker() -> TestBroker {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a broker listener");
    let address = listener.local_addr().expect("the broker's address");
    tokio::spawn(async move {
        axum::serve(listener, summrise_mesh::Broker::new().router())
            .await
            .expect("the test broker serves");
    });
    TestBroker {
        url: format!("http://{address}"),
    }
}

#[tokio::test]
async fn the_mesh_view_is_absent_without_a_broker() {
    let fixture = Fixture::new("mesh-absent");
    let session = fixture.authenticate().await;
    let (status, body) = send(fixture.app(), get("/mesh", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["configured"], json!(false));
    assert_eq!(body["broker"], Value::Null);
}

#[tokio::test]
async fn the_readiness_route_asks_the_broker_about_a_registered_device() {
    let broker = start_broker().await;
    let fixture = Fixture::with_mesh_broker("mesh-ready", &broker.url);
    let key = SigningKey::from_bytes(&[0x33; 32]);
    let (device_id, _token) = fixture.register(&key).await;

    // The device id IS the mesh peer id: register the same key at the broker.
    let peer = summrise_mesh::Identity::from_private_bytes(key.to_bytes());
    summrise_mesh::Rendezvous::new(peer, Vec::new(), 30_000)
        .register(&broker.url)
        .await
        .expect("the device registers at the broker");

    let session = fixture.authenticate().await;
    let (status, body) = send(
        fixture.app(),
        get(&format!("/fleet/{device_id}/mesh"), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["configured"], json!(true));
    assert_eq!(body["reachable"], json!(true), "{body}");
}

#[tokio::test]
async fn the_readiness_route_refuses_an_unregistered_device() {
    let broker = start_broker().await;
    let fixture = Fixture::with_mesh_broker("mesh-unregistered", &broker.url);
    let session = fixture.authenticate().await;
    let (status, _) = send(
        fixture.app(),
        get(&format!("/fleet/{}/mesh", "ab".repeat(32)), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // And without an operator session the route is not a public probe.
    let (status, _) = send(
        fixture.app(),
        get(&format!("/fleet/{}/mesh", "ab".repeat(32)), None),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// `SUMMRISE_P5_ROUTE` is process-wide and read per request; every test in this section holds this
/// lock for its whole fixture lifetime and clears the flag on drop.
static ROUTE_ENV_LOCK: Mutex<()> = Mutex::new(());

struct RouteEnv {
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl RouteEnv {
    fn set(&self, on: bool) {
        if on {
            std::env::set_var("SUMMRISE_P5_ROUTE", "1");
        } else {
            std::env::remove_var("SUMMRISE_P5_ROUTE");
        }
    }
}

impl Drop for RouteEnv {
    fn drop(&mut self) {
        std::env::remove_var("SUMMRISE_P5_ROUTE");
    }
}

fn route_env() -> RouteEnv {
    let lock = ROUTE_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    std::env::remove_var("SUMMRISE_P5_ROUTE");
    RouteEnv { _lock: lock }
}

/// **THE PEER DOOR ANSWERS A SIGNED ROUTE, OFF BY DEFAULT, AND NEVER FOR A REFUSAL.**
///
/// The route is additive to the door's one tenancy decision and one audit row: a signed
/// `RouteGrant v1` naming the caller, the target and the target's broker candidates, so an entry
/// node can dial instead of answering the typed `unavailable`. With the flag off the answer is
/// exactly what it was. An unknown name, an offline node or a token that may not ask stays the
/// existing bare refusal, with no route minted and no extra row.
#[tokio::test]
async fn the_peer_door_answers_a_signed_route_only_when_the_flag_is_on() {
    use summrise_protocol::route::RouteGrantEnvelope;

    let broker = start_broker().await;
    let fixture = Fixture::with_mesh_broker("peer-route", &broker.url);
    let server = TestServer::start(&fixture.console).await;
    let key = signing_key(0x6d);
    let (device_id, _token, mut device) = present_device(&fixture, &server, &key).await;
    register_services(&mut device, &["terminal.read"]).await;

    // The device id IS the mesh peer id: the broker registration is what the grant signs.
    let peer = summrise_mesh::Identity::from_private_bytes(key.to_bytes());
    let candidate = summrise_mesh::rendezvous::Candidate::new(
        summrise_mesh::rendezvous::CandidateKind::Udp,
        "127.0.0.1:51820",
        fixture.now_ms(),
    );
    summrise_mesh::Rendezvous::new(peer, vec![candidate], 30_000)
        .register(&broker.url)
        .await
        .expect("the device registers at the broker");

    let (caller_id, _) = fixture.register(&signing_key(0x6e)).await;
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
    let ask = json!({ "service": "terminal.read" });

    // The serving node's registration must reach the directory before the door resolves it.
    let mut resolved = None;
    for _ in 0..100 {
        let answer = send(
            fixture.app(),
            post_json_bearer("/peer/resolve", &caller, ask.clone()),
        )
        .await;
        if answer.0 == StatusCode::OK {
            resolved = Some(answer.1);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let body = resolved.expect("the service registration reached the directory");
    assert_eq!(body["resolution"], json!("resolved"));
    assert_eq!(body["device"], json!(device_id));
    assert!(body.get("route").is_none(), "off by default: {body}");

    let env = route_env();
    env.set(true);
    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/peer/resolve", &caller, ask.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["device"], json!(device_id), "the answer is unchanged");
    let route = RouteGrantEnvelope::from_value(&body["route"]).expect("a v1 route envelope");
    assert_eq!(route.route_grant.caller, caller_id);
    assert_eq!(route.route_grant.target, device_id);
    assert_eq!(route.route_grant.service.name.as_str(), "terminal.read");
    assert_eq!(route.route_grant.candidates.len(), 1, "{route:?}");
    assert_eq!(route.route_grant.candidates[0].addr, "127.0.0.1:51820");
    // The workspace and epoch are the console's own verified facts, not the request's.
    let stored: Value = serde_json::from_slice(
        &fs::read(fixture.config.data.join("workspace.json")).expect("the workspace file"),
    )
    .expect("the workspace is JSON");
    assert_eq!(route.route_grant.workspace, stored["id"]);
    assert_eq!(route.route_grant.grant_epoch, stored["grant_epoch"]);
    // Signed by the grant key every device pins.
    let signature: Vec<u8> = (0..route.signature.len())
        .step_by(2)
        .map(|index| {
            u8::from_str_radix(&route.signature[index..index + 2], 16).expect("lowercase hex")
        })
        .collect();
    SigningKey::from_bytes(&GRANT_SEED)
        .verifying_key()
        .verify_strict(
            route.canonical_message().as_bytes(),
            &ed25519_dalek::Signature::from_slice(&signature).expect("a signature"),
        )
        .expect("the console grant key signed the route");

    // A name nobody serves is still the same bare refusal, and it carries no route.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/peer/resolve",
            &caller,
            json!({ "service": "terminal.write" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body, json!({ "error": "workspace_policy_denied" }));
    assert!(!body.to_string().contains(&device_id), "no name disclosure");

    // The channel goes away: the directory row drops even though the broker registration is
    // fresh, so the door refuses with the same bare answer and mints nothing.
    drop(device);
    wait_until_offline(fixture.app(), &session, &device_id).await;
    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/peer/resolve", &caller, ask),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body, json!({ "error": "workspace_policy_denied" }));
    assert!(body.get("route").is_none());

    // One row per resolved call: the route is a second member of the answer, never a second row.
    let rows = audit_lines(&fixture)
        .iter()
        .filter(|line| line["kind"] == json!("peer.resolve"))
        .count();
    assert_eq!(
        rows, 2,
        "one row for the flag-off call and one for the flag-on call"
    );
}

/// **MESH REGISTRATION IS CANDIDATE LIVENESS, NOT PRESENCE.** The broker knowing a peer is
/// registered right now answers "can a dial reach it", never "is this machine present". The page's
/// presence answer is the console's own directory + live channel, so a fresh registration must
/// leave the fleet row exactly as it was: offline until a channel carries a frame.
#[tokio::test]
async fn a_mesh_registration_does_not_change_the_page_presence_answer() {
    let broker = start_broker().await;
    let fixture = Fixture::with_mesh_broker("presence-mesh", &broker.url);
    let key = signing_key(0x5b);
    let (device_id, _token) = fixture.register(&key).await;

    // The device id IS the mesh peer id: the same key is registered at the broker, fresh.
    let peer = summrise_mesh::Identity::from_private_bytes(key.to_bytes());
    summrise_mesh::Rendezvous::new(peer, Vec::new(), 30_000)
        .register(&broker.url)
        .await
        .expect("the device registers at the broker");
    let session = fixture.authenticate().await;

    // The readiness route (a broker lookup) sees the registration ...
    let (status, readiness) = send(
        fixture.app(),
        get(&format!("/fleet/{device_id}/mesh"), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{readiness}");
    assert_eq!(readiness["reachable"], json!(true), "{readiness}");

    // ... and the page's presence answer is unchanged: no channel has carried a frame.
    let row = fleet_row(fixture.app(), &session, &device_id).await;
    assert_eq!(row["online"], json!(false), "{row}");
}

/// **A FRESH REGISTRATION DOES NOT KEEP A ROW ONLINE.** Once the device channel goes away the
/// directory row is dropped even though the broker registration is still fresh: presence is the
/// live channel, and the registration is only what a dial would use.
#[tokio::test]
async fn an_offline_channel_drops_the_directory_row_even_if_the_registration_is_fresh() {
    let broker = start_broker().await;
    let fixture = Fixture::with_mesh_broker("presence-offline", &broker.url);
    let server = TestServer::start(&fixture.console).await;
    let key = signing_key(0x5c);

    let (device_id, _token, device) = present_device(&fixture, &server, &key).await;
    let peer = summrise_mesh::Identity::from_private_bytes(key.to_bytes());
    summrise_mesh::Rendezvous::new(peer, Vec::new(), 30_000)
        .register(&broker.url)
        .await
        .expect("the device registers at the broker");
    let session = fixture.authenticate().await;

    // A live channel is presence; the row is online.
    let row = fleet_row(fixture.app(), &session, &device_id).await;
    assert_eq!(row["online"], json!(true), "{row}");

    // The socket goes away; the registration is untouched.
    drop(device);
    let row = wait_until_offline(fixture.app(), &session, &device_id).await;
    assert_eq!(row["online"], json!(false), "{row}");

    let (status, readiness) = send(
        fixture.app(),
        get(&format!("/fleet/{device_id}/mesh"), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{readiness}");
    assert_eq!(
        readiness["reachable"],
        json!(true),
        "the registration is still fresh: {readiness}"
    );
}

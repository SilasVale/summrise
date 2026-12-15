//! the mesh broker view and the signed peer door.

use crate::common::{
    audit_lines, fleet_row, get, open_channel, post_json_bearer, present_device, register_services,
    send, signing_key, wait_for_services, wait_until_offline, Fixture, TestServer, GRANT_SEED,
};
use crate::revocation::seed_revoked_snapshot;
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

    // The flag is process-wide: hold the section's lock from the start, so this test's own
    // off-by-default ask cannot see another route test's flag on.
    let env = route_env();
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

/// **S2a: A NAMED DEVICE RESOLVES EXACTLY, AMONG SEVERAL HOLDERS.** Two devices register the
/// same service. A service-only ask still refuses the ambiguity, while an ask naming one
/// device resolves to that device and signs its route. A named device that holds nothing (even
/// while another holder has the name), an ill-shaped device, and a named device whose channel
/// is gone all collapse to the same bare refusal an unknown name gets - never a fallback to
/// another holder, never a named error.
#[tokio::test]
async fn the_peer_door_resolves_a_named_device_among_several_holders() {
    use summrise_protocol::route::RouteGrantEnvelope;

    let env = route_env();
    env.set(true);
    let broker = start_broker().await;
    let fixture = Fixture::with_mesh_broker("peer-route-device", &broker.url);
    let server = TestServer::start(&fixture.console).await;
    let key_b = signing_key(0x6d);
    let key_c = signing_key(0x6f);
    let (device_b, _token_b, mut chan_b) = present_device(&fixture, &server, &key_b).await;
    let (device_c, _token_c, mut chan_c) = present_device(&fixture, &server, &key_c).await;
    register_services(&mut chan_b, &["terminal.read"]).await;
    // Only C holds `files.read`: naming B for it must not fall back to C's row.
    register_services(&mut chan_c, &["terminal.read", "files.read"]).await;
    for (key, addr) in [(&key_b, "127.0.0.1:51820"), (&key_c, "127.0.0.1:51821")] {
        let peer = summrise_mesh::Identity::from_private_bytes(key.to_bytes());
        let candidate = summrise_mesh::rendezvous::Candidate::new(
            summrise_mesh::rendezvous::CandidateKind::Udp,
            addr,
            fixture.now_ms(),
        );
        summrise_mesh::Rendezvous::new(peer, vec![candidate], 30_000)
            .register(&broker.url)
            .await
            .expect("the device registers at the broker");
    }

    let (caller_id, _) = fixture.register(&signing_key(0x6e)).await;
    let session = fixture.authenticate().await;
    let (_, created) = fixture
        .create_token(
            &session,
            &caller_id,
            "node",
            &["terminal.read", "files.read"],
            false,
        )
        .await;
    let caller = created["token"].as_str().expect("the secret").to_owned();

    let ask = |body: Value| {
        let caller = caller.clone();
        let app = fixture.app();
        async move { send(app, post_json_bearer("/peer/resolve", &caller, body)).await }
    };
    // Both registrations are in the directory before any ask: no poll can blur the row count.
    wait_for_services(&fixture, &session, &device_b, Some(&["terminal.read"])).await;
    wait_for_services(
        &fixture,
        &session,
        &device_c,
        Some(&["files.read", "terminal.read"]),
    )
    .await;

    // C, named, resolves to C and signs C's route - no ambiguity with B's row.
    let (status, body) = ask(json!({ "service": "terminal.read", "device": device_c })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["device"], json!(device_c));
    let route = RouteGrantEnvelope::from_value(&body["route"]).expect("a v1 route envelope");
    assert_eq!(route.route_grant.target, device_c);
    assert_eq!(route.route_grant.caller, caller_id);

    // No device named: two admitted holders are still ambiguous, and no route is signed.
    let (status, body) = ask(json!({ "service": "terminal.read" })).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body, json!({ "error": "ambiguous_service" }));
    assert!(
        body.get("route").is_none(),
        "no route for an ambiguous ask: {body}"
    );

    // The other holder, named, resolves to itself - never to its fellow holder.
    let (status, body) = ask(json!({ "service": "terminal.read", "device": device_b })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["device"], json!(device_b));
    let route = RouteGrantEnvelope::from_value(&body["route"]).expect("a v1 route envelope");
    assert_eq!(route.route_grant.target, device_b);

    // C holds `files.read`; B is online and admitted but does not hold it. Naming B must not
    // borrow C's row: the bare unknown-name refusal, no route, and no holder named.
    let (status, body) = ask(json!({ "service": "files.read", "device": device_b })).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body, json!({ "error": "workspace_policy_denied" }));
    assert!(body.get("route").is_none(), "{body}");
    assert!(
        !body.to_string().contains(&device_c),
        "the actual holder is never named: {body}"
    );
    // The named holder itself still resolves for that same service.
    let (status, body) = ask(json!({ "service": "files.read", "device": device_c })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["device"], json!(device_c));
    let route = RouteGrantEnvelope::from_value(&body["route"]).expect("a v1 route envelope");
    assert_eq!(route.route_grant.target, device_c);

    // A well-shaped device that holds nothing: the bare unknown-name refusal, no fallback
    // to a holder, and neither holder's id in the answer.
    let nobody = "ab".repeat(32);
    let (status, body) = ask(json!({ "service": "terminal.read", "device": nobody })).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body, json!({ "error": "workspace_policy_denied" }));
    assert!(body.get("route").is_none());
    assert!(
        !body.to_string().contains(&device_b),
        "no holder named: {body}"
    );
    assert!(
        !body.to_string().contains(&device_c),
        "no holder named: {body}"
    );

    // An ill-shaped device collapses to the same unknown answer - never a 400 naming it.
    for bad in ["not-a-peer-id", "../escape", "ab"] {
        let (status, body) = ask(json!({ "service": "terminal.read", "device": bad })).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{bad}: {body}");
        assert_eq!(body, json!({ "error": "workspace_policy_denied" }), "{bad}");
        assert!(body.get("route").is_none(), "{bad}: {body}");
    }

    // A named device whose channel is gone is unknown too, row dropped on the read.
    drop(chan_c);
    wait_until_offline(fixture.app(), &session, &device_c).await;
    let (status, body) = ask(json!({ "service": "terminal.read", "device": device_c })).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body, json!({ "error": "workspace_policy_denied" }));
    assert!(body.get("route").is_none());

    // The audit keeps the door's existing shape: one `peer.resolve` row for each of the three
    // resolved asks, and one `denied` row for each of the refused asks - the route rides the
    // decision, never a second row.
    let lines = audit_lines(&fixture);
    let resolved = lines
        .iter()
        .filter(|line| line["kind"] == json!("peer.resolve"))
        .count();
    assert_eq!(resolved, 3, "one row per resolved ask: {lines:?}");
    let denied: Vec<&Value> = lines
        .iter()
        .filter(|line| line["kind"] == json!("denied"))
        .collect();
    let ambiguous = denied
        .iter()
        .filter(|line| line["detail"] == json!("ambiguous_service"))
        .count();
    assert_eq!(ambiguous, 1, "one row for the service-only ambiguity");
    let policy = denied
        .iter()
        .filter(|line| line["detail"] == json!("workspace_policy_denied"))
        .count();
    assert_eq!(
        policy, 6,
        "one row per unknown/unadmitted/offline/ill-shaped refusal: {denied:?}"
    );
    let named_b_missing = denied
        .iter()
        .filter(|line| line["tool"] == json!("files.read"))
        .collect::<Vec<_>>();
    assert_eq!(
        named_b_missing.len(),
        1,
        "only B's named files.read ask was refused: {named_b_missing:?}"
    );
    assert_eq!(
        named_b_missing[0]["detail"],
        json!("workspace_policy_denied")
    );
}

/// **S2a: A NAMED DEVICE STILL NEEDS THE WORKSPACE'S ADMISSION.** Under the strict profile a
/// named device that is online and holds the service is the bare unknown refusal and no route
/// is signed; granting that device admits it again, and only the admitted named ask resolves.
#[tokio::test]
async fn a_named_device_must_be_admitted_by_the_workspace_policy() {
    use summrise_protocol::route::RouteGrantEnvelope;

    let env = route_env();
    env.set(true);
    let broker = start_broker().await;
    let fixture = Fixture::with_mesh_broker("peer-route-device-policy", &broker.url);
    let server = TestServer::start(&fixture.console).await;
    let key = signing_key(0x71);
    let (device_id, _token, mut channel) = present_device(&fixture, &server, &key).await;
    register_services(&mut channel, &["terminal.read"]).await;
    let peer = summrise_mesh::Identity::from_private_bytes(key.to_bytes());
    let candidate = summrise_mesh::rendezvous::Candidate::new(
        summrise_mesh::rendezvous::CandidateKind::Udp,
        "127.0.0.1:51822",
        fixture.now_ms(),
    );
    summrise_mesh::Rendezvous::new(peer, vec![candidate], 30_000)
        .register(&broker.url)
        .await
        .expect("the device registers at the broker");

    let (caller_id, _) = fixture.register(&signing_key(0x72)).await;
    let session = fixture.authenticate().await;
    let (_, created) = fixture
        .create_token(&session, &caller_id, "node", &["terminal.read"], false)
        .await;
    let caller = created["token"].as_str().expect("the secret").to_owned();
    wait_for_services(&fixture, &session, &device_id, Some(&["terminal.read"])).await;
    let ask = json!({ "service": "terminal.read", "device": device_id });

    // Strict with no grant: the device holds the name but the profile does not admit it.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/workspace/policy", &session, json!({ "policy": "strict" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let before = audit_lines(&fixture).len();
    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/peer/resolve", &caller, ask.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body, json!({ "error": "workspace_policy_denied" }));
    assert!(body.get("device").is_none(), "{body}");
    assert!(body.get("route").is_none(), "{body}");
    let rows = audit_lines(&fixture)[before..].to_vec();
    assert_eq!(rows.len(), 1, "one denial row: {rows:?}");
    assert_eq!(rows[0]["kind"], json!("denied"));
    assert_eq!(rows[0]["detail"], json!("workspace_policy_denied"));
    assert_eq!(rows[0]["tool"], json!("terminal.read"));

    // Granting the device admits it: the same named ask now resolves and signs its route.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/workspace/grants",
            &session,
            json!({ "device_id": device_id }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/peer/resolve", &caller, ask),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["device"], json!(device_id));
    let route = RouteGrantEnvelope::from_value(&body["route"]).expect("a v1 route envelope");
    assert_eq!(route.route_grant.target, device_id);
    let resolved = audit_lines(&fixture)
        .iter()
        .filter(|line| line["kind"] == json!("peer.resolve"))
        .count();
    assert_eq!(resolved, 1, "only the admitted named ask resolved");
}

/// **S2a: A REVOKED NAMED DEVICE IS THE SAME BARE REFUSAL AND MINTS NOTHING.** The device is
/// online, registered and has broker candidates, so only the revocation snapshot refuses it:
/// the wire answer is the unknown-name one, its own audit detail is `revoked_peer`, and no
/// device id or RouteGrant leaves the door.
#[tokio::test]
async fn a_named_revoked_device_is_denied_without_a_route() {
    let env = route_env();
    env.set(true);
    let broker = start_broker().await;
    let mut fixture = Fixture::with_mesh_broker("peer-route-device-revoked", &broker.url);
    let victim_key = signing_key(0x73);
    let (victim, victim_token) = fixture.register(&victim_key).await;
    let (caller_id, _) = fixture.register(&signing_key(0x74)).await;
    seed_revoked_snapshot(&mut fixture, std::slice::from_ref(&victim));
    let session = fixture.authenticate().await;
    let (_, created) = fixture
        .create_token(&session, &caller_id, "node", &["terminal.read"], false)
        .await;
    let caller = created["token"].as_str().expect("the secret").to_owned();
    let server = TestServer::start(&fixture.console).await;
    let mut channel = open_channel(&server, &victim, &victim_token)
        .await
        .expect("the revoked peer's already-registered channel still opens");
    register_services(&mut channel, &["terminal.read"]).await;
    let peer = summrise_mesh::Identity::from_private_bytes(victim_key.to_bytes());
    let candidate = summrise_mesh::rendezvous::Candidate::new(
        summrise_mesh::rendezvous::CandidateKind::Udp,
        "127.0.0.1:51823",
        fixture.now_ms(),
    );
    summrise_mesh::Rendezvous::new(peer, vec![candidate], 30_000)
        .register(&broker.url)
        .await
        .expect("the revoked device's broker registration is fresh");
    wait_for_services(&fixture, &session, &victim, Some(&["terminal.read"])).await;
    // The channel is live, so the refusal below is the snapshot, not presence.
    let row = fleet_row(fixture.app(), &session, &victim).await;
    assert_eq!(row["online"], json!(true), "{row}");

    let before = audit_lines(&fixture).len();
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/peer/resolve",
            &caller,
            json!({ "service": "terminal.read", "device": victim }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body, json!({ "error": "workspace_policy_denied" }));
    assert!(body.get("device").is_none(), "no device id leaves the door");
    assert!(body.get("route").is_none(), "no RouteGrant is minted");
    let rows = audit_lines(&fixture)[before..].to_vec();
    assert_eq!(rows.len(), 1, "one denial row: {rows:?}");
    assert_eq!(rows[0]["kind"], json!("denied"));
    assert_eq!(rows[0]["detail"], json!("revoked_peer"));
    assert_eq!(rows[0]["tool"], json!("terminal.read"));
    let resolved = audit_lines(&fixture)
        .iter()
        .filter(|line| line["kind"] == json!("peer.resolve"))
        .count();
    assert_eq!(resolved, 0, "no resolved row for a revoked named device");
}

use std::fs;
use std::sync::{Arc, Mutex};

use ed25519_dalek::{Signer, SigningKey};
use serde_json::json;
use summrise_core::grant::{canonical_message, Grant, GrantEnvelope};
use summrise_core::mesh::PathState;
use summrise_mesh::broker::Broker;
use summrise_mesh::relay::RelayServer;
use summrise_mesh::rendezvous::{now_ms, Candidate, CandidateKind, Rendezvous};
use summrise_mesh::REGISTRATION_TTL_MS;
use summrise_protocol::route::{
    CandidateKind as RouteCandidateKind, RouteCandidate, RouteGrantEnvelope, RouteGrantV1,
};
use summrise_protocol::{ServiceName, ServiceRef, UriScheme};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};
use tokio::time::timeout;

use super::*;
use crate::capabilities::terminal;
use crate::test_support::TempDir;

/// How long a test waits for something that must happen.
const PATIENCE: Duration = Duration::from_secs(10);

/// The punch budget the direct tests use: long enough for a loopback QUIC handshake.
const DIRECT_PUNCH_TIMEOUT_MS: u64 = 2_000;

/// The punch budget the forced-relay test uses: long enough to fail, short enough to be quick.
const DEAD_PUNCH_TIMEOUT_MS: u64 = 300;

const SIGNING_SEED: [u8; 32] = [0x51; 32];

fn signing() -> SigningKey {
    SigningKey::from_bytes(&SIGNING_SEED)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A real broker on an ephemeral loopback port, serving for the test's lifetime.
async fn start_broker() -> String {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    tokio::spawn(async move {
        axum::serve(listener, Broker::new().router())
            .await
            .expect("the test broker serves");
    });
    format!("http://{address}")
}

/// A real relay on an ephemeral loopback port, serving for the test's lifetime.
async fn start_relay() -> SocketAddr {
    let bind: SocketAddr = "127.0.0.1:0".parse().expect("a loopback address");
    let server = RelayServer::bind(bind, Duration::from_secs(5))
        .await
        .expect("a relay");
    let address = server.local_addr();
    tokio::spawn(async move { server.run().await });
    address
}

/// One device instance: its own data directory, identity file, MCP handler and mesh link.
struct Device {
    config: Config,
    server: DeviceServer,
    link: MeshLink,
    _dir: TempDir,
}

impl Device {
    fn peer_id(&self) -> String {
        self.link.peer_id()
    }
}

fn device_config(label: &str, broker: Option<&str>, relay: Option<&str>) -> (TempDir, Config) {
    let dir = TempDir::new(label);
    let install = dir.join("install");
    let data = dir.join("data");
    let files_root = dir.join("workspace");
    for path in [&install, &data, &files_root] {
        fs::create_dir_all(path).expect("the fixture directory is creatable");
    }
    let config = Config {
        install,
        data,
        port: 0,
        token_file: dir.join("token"),
        files_root,
        files_shared_root: None,
        release_version: None,
        release_sha: None,
        release_channel: None,
        supervised: false,
        console_url: None,
        console_token_file: None,
        console_allow_plaintext: false,
        mesh_broker: broker.map(str::to_owned),
        mesh_relay: relay.map(str::to_owned),
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: false,
        entry: crate::entry::EntryConfig::default(),
    };
    (dir, config)
}

fn device(label: &str, broker: &str, relay: Option<SocketAddr>) -> Device {
    let relay = relay.map(|address| address.to_string());
    let (dir, config) = device_config(label, Some(broker), relay.as_deref());
    let server = DeviceServer::new(&config, terminal::Limits::default());
    let link = MeshLink::from_config(&config)
        .expect("the fixture's facts build a link")
        .expect("the fixture names a broker");
    Device {
        config,
        server,
        link,
        _dir: dir,
    }
}

/// Two devices, the higher-keyed one dialing the other.
///
/// The direct role is a function of the two keys — the higher key is the TLS client and dials,
/// the lower is the server and accepts — so the fixture discovers which device dials instead of
/// assuming, and asserts the rule it relies on.
fn ordered(first: Device, second: Device) -> (Device, Device) {
    let (dialer, target) = if first.peer_id() > second.peer_id() {
        (first, second)
    } else {
        (second, first)
    };
    assert!(
        dialer.peer_id() > target.peer_id(),
        "the dialer is the higher key; the session computes the role from the two keys"
    );
    (dialer, target)
}

/// A joined pair: the target serving through the shipped [`serve`], the dialer connected to it.
struct Pair {
    target: Device,
    /// Held for the lifetime of the pair: dropping the session closes the channel.
    _session: MeshSession,
    channel: Channel,
    _dialer: Device,
    _serving: JoinHandle<Result<(), MeshError>>,
}

impl Pair {
    /// Send one frame and read its answer.
    async fn ask(&mut self, mcp: Value, grant: Option<GrantEnvelope>) -> Value {
        let payload = match grant {
            Some(grant) => json!({ "id": 7, "mcp": mcp, "grant": grant }),
            None => json!({ "id": 7, "mcp": mcp }),
        };
        self.exchange(payload).await
    }

    /// Send a payload exactly as given — for a frame the harness cannot build from a grant.
    async fn exchange(&mut self, payload: Value) -> Value {
        let request = Frame {
            kind: Kind::Req,
            id: 7,
            payload,
        };
        self.channel
            .send_frame(&request)
            .await
            .expect("the request goes out");
        let reply = timeout(PATIENCE, self.channel.recv_frame())
            .await
            .expect("the answer timed out")
            .expect("the answer arrives");
        assert_eq!(reply.kind, Kind::Res, "the target answers with a response");
        assert_eq!(reply.id, 7, "the mesh id correlates the answer");
        reply.payload
    }
}

/// Start the target's serving task and dial it from the dialer.
async fn connect(
    dialer: &Device,
    target: &Device,
) -> (MeshSession, Channel, JoinHandle<Result<(), MeshError>>) {
    let target_session = target.link.join().await.expect("the target joins the mesh");
    let serving = tokio::spawn(serve(
        target_session.serve_half(),
        target.server.clone(),
        signing().verifying_key(),
        target.peer_id(),
        target.link.route,
    ));
    let mut session = dialer.link.join().await.expect("the dialer joins the mesh");
    let channel = timeout(PATIENCE, session.connect(&target.peer_id(), now_ms()))
        .await
        .expect("the connect timed out")
        .expect("the channel opens");
    (session, channel, serving)
}

/// A joined pair on a fresh broker and relay, dialing directly.
async fn pair(label: &str) -> Pair {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (mut dialer, target) = ordered(
        device(&format!("{label}-a"), &broker, Some(relay)),
        device(&format!("{label}-b"), &broker, Some(relay)),
    );
    dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;

    let (session, channel, serving) = connect(&dialer, &target).await;
    assert!(
        channel.is_direct(),
        "the direct path is the one this fixture must exercise"
    );
    Pair {
        target,
        _session: session,
        channel,
        _dialer: dialer,
        _serving: serving,
    }
}

fn state_call(id: u64) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": { "name": "state.get", "arguments": {} },
    })
}

fn write_call(id: u64, path: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {
            "name": "files.write",
            "arguments": { "path": path, "content": "must not land" }
        },
    })
}

fn signed_by(key: &SigningKey, grant: Grant) -> GrantEnvelope {
    let signature = key.sign(canonical_message(&grant).as_bytes());
    GrantEnvelope {
        grant,
        signature: hex(&signature.to_bytes()),
    }
}

fn grant_for(device_id: &str, tools: &[&str], expires_at_ms: u64) -> GrantEnvelope {
    signed_by(
        &signing(),
        Grant {
            device_id: device_id.to_owned(),
            tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
            expires_at_ms,
            allow_destructive: false,
            nonce: String::new(),
            grant_epoch: 0,
        },
    )
}

fn audit_lines(config: &Config) -> Vec<Value> {
    match fs::read_to_string(config.data.join("events.jsonl")) {
        Ok(contents) => contents
            .lines()
            .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
            .collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => panic!("the audit log is readable: {error}"),
    }
}

// ---------------------------------------------------------------------------------------
// P5-2: the caller-side dial.
// ---------------------------------------------------------------------------------------

/// The v1 route the router would have signed, signed by `key`.
fn route_signed(key: &SigningKey, route_grant: RouteGrantV1) -> RouteGrantEnvelope {
    let signature = key.sign(route_grant.canonical_message().as_bytes());
    RouteGrantEnvelope {
        route_grant,
        signature: hex(&signature.to_bytes()),
    }
}

/// A well-formed v1 route from `caller` to `target`, signed by the pinned console key.
fn route_for(
    caller: &str,
    target: &str,
    candidates: Vec<RouteCandidate>,
) -> RouteGrantEnvelope {
    let now = now_ms();
    route_signed(
        &signing(),
        RouteGrantV1 {
            v: 1,
            id: "0123456789abcdef".to_owned(),
            workspace: "ab".repeat(16),
            caller: caller.to_owned(),
            target: target.to_owned(),
            service: ServiceRef::new(
                UriScheme::Mcp,
                ServiceName::parse("state.get").expect("a service name"),
            ),
            grant_epoch: 1,
            issued_at_ms: now,
            expires_at_ms: now + 30_000,
            candidates,
        },
    )
}

/// A dialer over `device`'s link, with the dial flag set explicitly.
fn dialer(device: &Device, dial: bool) -> Dialer {
    let mut link = device.link.clone();
    link.dial = dial;
    Dialer::new(link, device.server.revocations().clone())
}

/// Start a device's serving session, keeping the task alive for the fixture's lifetime.
async fn start_serving(device: &Device) -> JoinHandle<Result<(), MeshError>> {
    let session = device.link.join().await.expect("the device joins the mesh");
    tokio::spawn(serve(
        session.serve_half(),
        device.server.clone(),
        signing().verifying_key(),
        device.peer_id(),
        device.link.route,
    ))
}

/// Overwrite `target`'s broker row with a UDP address that reads nothing.
///
/// This is the "tampered lookup" the identity pin must survive: the broker is a meeting place
/// on plaintext HTTP, never an authority for who may be called.
async fn poison_candidate(broker: &str, target: &Device) -> UdpSocket {
    let dead = UdpSocket::bind("127.0.0.1:0")
        .await
        .expect("a dead UDP port");
    let address = dead.local_addr().expect("the dead address");
    Rendezvous::new(
        target.link.identity.clone(),
        vec![Candidate::new(
            CandidateKind::Udp,
            address.to_string(),
            now_ms(),
        )],
        REGISTRATION_TTL_MS,
    )
    .register(broker)
    .await
    .expect("the dead candidate is registered");
    // The socket is returned and held by the test: a dropped one would free the port for a
    // real listener, and the fixture needs an address that reads nothing.
    dead
}

/// A TCP tee in front of `upstream`: every byte the client writes is captured and forwarded.
///
/// The relay is a blind splice, so what a client sends it is the only thing this fixture can
/// observe; capturing it is how "opaque ciphertext" becomes an assertion rather than a claim.
async fn tee(upstream: SocketAddr) -> (SocketAddr, Arc<Mutex<Vec<u8>>>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a tee listener");
    let address = listener.local_addr().expect("the tee address");
    let captured: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&captured);
    tokio::spawn(async move {
        loop {
            let Ok((inbound, _)) = listener.accept().await else {
                return;
            };
            let Ok(outbound) = tokio::net::TcpStream::connect(upstream).await else {
                return;
            };
            let sink = Arc::clone(&sink);
            tokio::spawn(async move {
                let (mut read_in, mut write_in) = inbound.into_split();
                let (mut read_out, mut write_out) = outbound.into_split();
                let up = tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    loop {
                        let n = read_in.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        if let Ok(mut captured) = sink.lock() {
                            captured.extend_from_slice(&buf[..n]);
                        }
                        if write_out.write_all(&buf[..n]).await.is_err() {
                            break;
                        }
                    }
                });
                let down = tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    loop {
                        let n = read_out.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        if write_in.write_all(&buf[..n]).await.is_err() {
                            break;
                        }
                    }
                });
                let _ = up.await;
                let _ = down.await;
            });
        }
    });
    (address, captured)
}

#[tokio::test]
async fn a_serving_device_can_also_dial_on_a_second_session_with_the_same_key() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (dialer_device, target) = ordered(
        device("mesh-dial-serve-a", &broker, Some(relay)),
        device("mesh-dial-serve-b", &broker, Some(relay)),
    );
    // This device is already serving on its first session: `serve` borrows it, so a second
    // session with the same identity is the only way it can also dial.
    let _own_serving = start_serving(&dialer_device).await;
    let _target_serving = start_serving(&target).await;

    let mut dialer = dialer(&dialer_device, true);
    dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    let route = route_for(&dialer_device.peer_id(), &target.peer_id(), Vec::new());
    let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
    let dialed = timeout(
        PATIENCE,
        dialer.dial(
            &route,
            &signing().verifying_key(),
            state_call(201),
            Some(grant),
            "call-201",
        ),
    )
    .await
    .expect("the dial timed out")
    .expect("the second session dials while the first serves");

    assert_eq!(dialed.answer["result"]["id"], 201, "{}", dialed.answer);
    assert!(dialer.has_session(), "the dial opened its own session");
}

#[tokio::test]
async fn a_route_grant_names_the_peer_the_channel_authenticated() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (dialer_device, target) = ordered(
        device("mesh-dial-name-a", &broker, Some(relay)),
        device("mesh-dial-name-b", &broker, Some(relay)),
    );
    let _target_serving = start_serving(&target).await;

    let mut dialer = dialer(&dialer_device, true);
    dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    let route = route_for(&dialer_device.peer_id(), &target.peer_id(), Vec::new());
    let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
    let dialed = timeout(
        PATIENCE,
        dialer.dial(
            &route,
            &signing().verifying_key(),
            state_call(202),
            Some(grant),
            "call-202",
        ),
    )
    .await
    .expect("the dial timed out")
    .expect("the route dials");

    assert_eq!(
        dialed.peer_id, route.route_grant.target,
        "the channel's authenticated key is the peer the grant names"
    );
    assert_eq!(dialed.peer_id, target.peer_id());
}

#[tokio::test]
async fn a_tampered_broker_lookup_cannot_change_the_target() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (dialer_device, target) = ordered(
        device("mesh-dial-tamper-a", &broker, Some(relay)),
        device("mesh-dial-tamper-b", &broker, Some(relay)),
    );
    let _target_serving = start_serving(&target).await;
    let _dead = poison_candidate(&broker, &target).await;

    let mut dialer = dialer(&dialer_device, true);
    dialer.link.punch_timeout_ms = DEAD_PUNCH_TIMEOUT_MS;
    let route = route_for(&dialer_device.peer_id(), &target.peer_id(), Vec::new());
    let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
    let dialed = timeout(
        PATIENCE,
        dialer.dial(
            &route,
            &signing().verifying_key(),
            state_call(203),
            Some(grant),
            "call-203",
        ),
    )
    .await
    .expect("the dial timed out")
    .expect("the relay floor still reaches the peer the grant names");

    assert_eq!(
        dialed.peer_id,
        target.peer_id(),
        "the authenticated key is the grant's target even though the lookup lied"
    );
    assert!(
        !dialed.direct,
        "the lie costs the direct path, never the target"
    );
}

#[tokio::test]
async fn a_wrong_pin_fails_without_fallback() {
    let broker = start_broker().await;
    let dialer_device = device("mesh-dial-pin", &broker, None);
    let other = SigningKey::from_bytes(&[0x77; 32]);
    let now = now_ms();
    let route = route_signed(
        &other,
        RouteGrantV1 {
            v: 1,
            id: "fedcba9876543210".to_owned(),
            workspace: "ab".repeat(16),
            caller: dialer_device.peer_id(),
            target: "11".repeat(32),
            service: ServiceRef::new(
                UriScheme::Mcp,
                ServiceName::parse("state.get").expect("a service name"),
            ),
            grant_epoch: 1,
            issued_at_ms: now,
            expires_at_ms: now + 30_000,
            candidates: Vec::new(),
        },
    );

    let mut dialer = dialer(&dialer_device, true);
    let error = dialer
        .dial(
            &route,
            &signing().verifying_key(),
            state_call(204),
            None,
            "call-204",
        )
        .await
        .expect_err("a route signed by an unpinned key is refused");

    assert!(matches!(error, DialError::BadSignature), "{error}");
    assert!(
        !dialer.has_session(),
        "a bad signature is refused before any session or relay fallback"
    );
    assert!(
        audit_lines(&dialer_device.config).is_empty(),
        "a refused route writes no ingress row"
    );
}

#[tokio::test]
async fn with_no_relay_a_direct_failure_is_relay_unavailable() {
    let broker = start_broker().await;
    let (dialer_device, target) = ordered(
        device("mesh-dial-norelay-a", &broker, None),
        device("mesh-dial-norelay-b", &broker, None),
    );
    let _target_serving = start_serving(&target).await;
    let _dead = poison_candidate(&broker, &target).await;

    let mut dialer = dialer(&dialer_device, true);
    dialer.link.punch_timeout_ms = DEAD_PUNCH_TIMEOUT_MS;
    let route = route_for(&dialer_device.peer_id(), &target.peer_id(), Vec::new());
    let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
    let error = timeout(
        PATIENCE,
        dialer.dial(
            &route,
            &signing().verifying_key(),
            state_call(205),
            Some(grant),
            "call-205",
        ),
    )
    .await
    .expect("the dial is bounded")
    .expect_err("a failed direct path with no relay floor cannot open");

    assert!(
        matches!(error, DialError::Session(SessionError::RelayUnavailable)),
        "{error}"
    );
}

/// A one-shot route is spent by a channel, not by an attempt: a connect that failed opened
/// nothing, so the same route can be dialed again - and fails for the transport reason, not
/// because the id was burned on the way.
#[tokio::test]
async fn a_failed_connect_does_not_burn_the_route() {
    let broker = start_broker().await;
    let (dialer_device, target) = ordered(
        device("mesh-dial-retry-a", &broker, None),
        device("mesh-dial-retry-b", &broker, None),
    );
    let _target_serving = start_serving(&target).await;
    let _dead = poison_candidate(&broker, &target).await;

    let mut dialer = dialer(&dialer_device, true);
    dialer.link.punch_timeout_ms = DEAD_PUNCH_TIMEOUT_MS;
    let route = route_for(&dialer_device.peer_id(), &target.peer_id(), Vec::new());
    let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
    for attempt in 0..2 {
        let error = timeout(
            PATIENCE,
            dialer.dial(
                &route,
                &signing().verifying_key(),
                state_call(206 + attempt),
                Some(grant.clone()),
                "call-retry",
            ),
        )
        .await
        .expect("the dial is bounded")
        .expect_err("a failed direct path with no relay floor cannot open");
        assert!(
            matches!(error, DialError::Session(SessionError::RelayUnavailable)),
            "attempt {attempt}: {error}"
        );
    }
}

/// The spent-route ledger is bounded by expiry: a route that can no longer pass the expiry
/// check is forgotten instead of being kept for the process lifetime.
#[tokio::test]
async fn a_dialer_forgets_routes_that_expired() {
    let broker = start_broker().await;
    let device = device("mesh-dial-prune", &broker, None);
    let mut dialer = dialer(&device, true);
    let now = now_ms();
    dialer
        .used
        .insert("expired".to_owned(), now.saturating_sub(1));
    dialer.used.insert("live".to_owned(), now + 60_000);

    dialer.forget_expired_routes(now);
    assert_eq!(dialer.used.len(), 1);
    assert!(dialer.used.contains_key("live"));
}

#[tokio::test]
async fn a_relayed_call_carries_opaque_ciphertext() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (dialer_device, mut target) = ordered(
        device("mesh-dial-opaque-a", &broker, Some(relay)),
        device("mesh-dial-opaque-b", &broker, Some(relay)),
    );
    // The tee is a transport in front of the relay, so both ends must name
    // it: a relay set is shared configuration, and a target refuses a relay
    // it does not configure (C2-4).
    let (tee_address, captured) = tee(relay).await;
    target.link.relays = vec![tee_address];
    let _target_serving = start_serving(&target).await;
    let _dead = poison_candidate(&broker, &target).await;

    let mut dialer = dialer(&dialer_device, true);
    dialer.link.relays = vec![tee_address];
    dialer.link.punch_timeout_ms = DEAD_PUNCH_TIMEOUT_MS;
    let route = route_for(&dialer_device.peer_id(), &target.peer_id(), Vec::new());
    let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
    let dialed = timeout(
        PATIENCE,
        dialer.dial(
            &route,
            &signing().verifying_key(),
            state_call(206),
            Some(grant),
            "call-206",
        ),
    )
    .await
    .expect("the relayed dial timed out")
    .expect("the relay floor answers");

    assert!(!dialed.direct, "this fixture must exercise the relay");
    assert_eq!(dialed.answer["result"]["id"], 206);
    let bytes = captured.lock().expect("the capture").clone();
    assert!(
        !bytes.is_empty(),
        "the relay connection carried bytes the fixture saw"
    );
    for marker in [
        b"state.get".as_slice(),
        b"jsonrpc".as_slice(),
        b"mesh.dial".as_slice(),
        b"route_grant".as_slice(),
    ] {
        assert!(
            !bytes.windows(marker.len()).any(|window| window == marker),
            "the relay must never see plaintext {:?}",
            String::from_utf8_lossy(marker)
        );
    }
}

#[tokio::test]
async fn the_caller_writes_an_ingress_row_and_no_authorization_row() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (dialer_device, target) = ordered(
        device("mesh-dial-row-a", &broker, Some(relay)),
        device("mesh-dial-row-b", &broker, Some(relay)),
    );
    let _target_serving = start_serving(&target).await;

    let mut dialer = dialer(&dialer_device, true);
    dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    let route = route_for(&dialer_device.peer_id(), &target.peer_id(), Vec::new());
    let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
    timeout(
        PATIENCE,
        dialer.dial(
            &route,
            &signing().verifying_key(),
            state_call(207),
            Some(grant),
            "call-207",
        ),
    )
    .await
    .expect("the dial timed out")
    .expect("the route dials");

    let lines = audit_lines(&dialer_device.config);
    assert_eq!(
        lines.len(),
        1,
        "the caller writes one ingress/routing row: {lines:?}"
    );
    assert_eq!(lines[0]["event"], "begin");
    assert_eq!(lines[0]["tool"], "mesh.dial");
    assert_eq!(
        lines[0]["decision"], "defer",
        "the caller decides nothing: authorization is the target's: {lines:?}"
    );
    assert_eq!(
        lines[0]["call"], "call-207",
        "the row shares the request id"
    );
    assert_eq!(lines[0]["peer"], target.peer_id());
    assert_eq!(lines[0]["transport"], "mesh");
}

#[tokio::test]
async fn the_flags_off_path_never_opens_a_second_session() {
    let broker = start_broker().await;
    let dialer_device = device("mesh-dial-off", &broker, None);
    let route = route_for(&dialer_device.peer_id(), &"11".repeat(32), Vec::new());
    let mut dialer = dialer(&dialer_device, false);

    let error = dialer
        .dial(
            &route,
            &signing().verifying_key(),
            state_call(208),
            None,
            "call-208",
        )
        .await
        .expect_err("the flag is off");

    assert!(matches!(error, DialError::Disabled), "{error}");
    assert!(
        !dialer.has_session(),
        "no second session is opened when the flag is off"
    );
    assert!(audit_lines(&dialer_device.config).is_empty());
}

#[tokio::test]
async fn no_inbound_port_is_opened() {
    // The device's one inbound TCP surface is its HTTP port. A dial is outbound, so after it
    // that port must still be free: the caller opened no second door into itself. The port is
    // fixed and outside the ephemeral range so a parallel test's `:0` bind cannot take it
    // between the probe and the assertion.
    const PORT: u16 = 61_337;
    let probe = std::net::TcpListener::bind(("127.0.0.1", PORT))
        .expect("the fixture port is free before the dial");
    drop(probe);

    let broker = start_broker().await;
    let relay = start_relay().await;
    let (mut dialer_device, target) = ordered(
        device("mesh-dial-port-a", &broker, Some(relay)),
        device("mesh-dial-port-b", &broker, Some(relay)),
    );
    // Point the fixture's HTTP port at the probed one: if the dial started the inbound
    // surface, something would listen there.
    dialer_device.config.port = PORT;
    dialer_device.link = MeshLink::from_config(&dialer_device.config)
        .expect("the fixture's facts build a link")
        .expect("the fixture names a broker");
    let _target_serving = start_serving(&target).await;

    let mut dialer = dialer(&dialer_device, true);
    dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    let route = route_for(&dialer_device.peer_id(), &target.peer_id(), Vec::new());
    let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
    timeout(
        PATIENCE,
        dialer.dial(
            &route,
            &signing().verifying_key(),
            state_call(209),
            Some(grant),
            "call-209",
        ),
    )
    .await
    .expect("the dial timed out")
    .expect("the route dials");

    // The port scan: a connect is refused and the port is bindable again, so nothing the
    // dial did is listening on it.
    assert!(
        std::net::TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], PORT)),
            Duration::from_millis(500)
        )
        .is_err(),
        "the dial opened no inbound port on the caller"
    );
    std::net::TcpListener::bind(("127.0.0.1", PORT))
        .expect("nothing holds the caller's HTTP port after a dial");
    assert!(
        dialer.link.bind.ip().is_loopback(),
        "the dial's endpoint binds loopback, never a wildcard: {}",
        dialer.link.bind
    );
}

#[test]
fn no_broker_flag_is_no_mesh_link() {
    let (_dir, config) = device_config("mesh-absent", None, None);
    assert!(
        MeshLink::from_config(&config)
            .expect("an absent mesh is not an error")
            .is_none(),
        "absent flags mean nothing changes"
    );
}

/// **THE 1 MiB FRAME CAP HOLDS ON THE DEVICE PATH.** A request whose payload encodes past
/// [`summrise_mesh::frame::MAX_FRAME_BYTES`] is refused at the caller with the typed oversize
/// error, before any byte reaches the callee: the callee writes no audit row and the channel
/// stays usable for the next legal call.
#[tokio::test]
async fn one_mesh_frame_over_one_mib_is_refused_before_allocation() {
    let mut pair = pair("mesh-oversize").await;
    let target = pair.target.peer_id();
    let before = audit_lines(&pair.target.config);

    let oversized = json!({
        "id": 7,
        "mcp": state_call(1),
        "grant": grant_for(&target, &["state.get"], now_ms() + 60_000),
        "pad": "x".repeat(summrise_mesh::frame::MAX_FRAME_BYTES),
    });
    let request = Frame {
        kind: Kind::Req,
        id: 7,
        payload: oversized,
    };
    let error = pair
        .channel
        .send_frame(&request)
        .await
        .expect_err("a frame over the cap cannot be written");
    match error {
        SessionError::Frame(summrise_mesh::FrameError::Oversize { max, .. }) => {
            assert_eq!(max, summrise_mesh::frame::MAX_FRAME_BYTES);
        }
        other => panic!("expected the typed oversize refusal, got {other}"),
    }

    assert_eq!(
        audit_lines(&pair.target.config),
        before,
        "a frame the caller could not write never reaches the callee"
    );

    let grant = grant_for(&target, &["state.get"], now_ms() + 60_000);
    let answer = pair.ask(state_call(2), Some(grant)).await;
    assert!(
        answer.get("result").is_some(),
        "the refusal is per frame, not per channel: {answer}"
    );
}

#[test]
fn the_broker_url_must_be_the_plain_http_origin_the_rendezvous_speaks() {
    for broker in [
        "",
        "127.0.0.1:8080",
        "https://broker.example.test",
        "ftp://broker.example.test",
        "http://",
        "http://broker.example.test/path",
    ] {
        let (_dir, config) = device_config("mesh-bad-broker", Some(broker), None);
        let error = MeshLink::from_config(&config)
            .expect_err("a URL the rendezvous cannot use is refused at startup");
        assert!(
            matches!(error, MeshError::BadBroker { .. }),
            "{broker:?} must be a typed refusal: {error}"
        );
    }

    let (_dir, config) = device_config("mesh-good-broker", Some("http://127.0.0.1:8080"), None);
    let link = MeshLink::from_config(&config)
        .expect("a loopback origin is the broker's own shape")
        .expect("the broker flag is present");
    assert_eq!(
        link.brokers[0].origin.to_string().trim_end_matches('/'),
        "http://127.0.0.1:8080",
        "the origin is what the rendezvous client dials; `Uri` spells its empty path as /"
    );
}

#[test]
fn a_bad_pin_is_a_startup_refusal_named_by_its_flag() {
    let (_dir, mut config) = device_config("mesh-bad-pin", Some("http://127.0.0.1:8080"), None);
    config.mesh_broker_pin = Some("not-a-pin".to_owned());
    let error = MeshLink::from_config(&config).expect_err("a bad pin is refused at startup");
    assert!(matches!(error, MeshError::BadPin(_)), "{error}");
    assert!(
        error.to_string().contains(MESH_BROKER_PIN_FLAG),
        "the refusal names the flag: {error}"
    );
}

#[test]
fn a_pin_next_without_a_primary_pin_is_refused() {
    let (_dir, mut config) =
        device_config("mesh-pin-next", Some("http://127.0.0.1:8080"), None);
    config.mesh_broker_pin_next = Some(Identity::generate().public_hex());
    let error = MeshLink::from_config(&config).expect_err("a rotation pin needs a current pin");
    assert!(matches!(error, MeshError::BadPin(_)), "{error}");
    assert!(
        error.to_string().contains(MESH_BROKER_PIN_NEXT_FLAG),
        "the refusal names the flag: {error}"
    );
}

#[test]
fn a_pin_with_a_plaintext_broker_is_refused() {
    let (_dir, mut config) =
        device_config("mesh-pin-http", Some("http://127.0.0.1:8080"), None);
    config.mesh_broker_pin = Some(Identity::generate().public_hex());
    let error = MeshLink::from_config(&config)
        .expect_err("a pin that can never be used is refused, not ignored");
    assert!(matches!(error, MeshError::BadBroker { .. }), "{error}");
}

#[test]
fn an_https_broker_needs_a_pin_and_builds_the_trust() {
    let (_dir, mut config) =
        device_config("mesh-https", Some("https://broker.example.test:8443"), None);
    let error =
        MeshLink::from_config(&config).expect_err("an https broker without a pin is refused");
    assert!(matches!(error, MeshError::BadBroker { .. }), "{error}");

    let pin = Identity::generate().public_hex();
    config.mesh_broker_pin = Some(pin.clone());
    let link = MeshLink::from_config(&config)
        .expect("https with a pin builds")
        .expect("the broker flag is present");
    assert_eq!(link.brokers[0].origin.scheme_str(), Some("https"));
    assert_eq!(
        link.mesh_config().broker_trust.pins().len(),
        1,
        "the link hands the pin to the session instead of dropping it"
    );
    assert_eq!(
        link.mesh_config().broker_trust.pins()[0],
        Identity::public_from_hex(&pin).expect("the pin is a public key")
    );
}

#[test]
fn a_public_plaintext_broker_needs_the_insecure_opt_in() {
    let (_dir, mut config) =
        device_config("mesh-public", Some("http://203.0.113.9:8080"), None);
    let error = MeshLink::from_config(&config)
        .expect_err("plaintext to a public address is refused by default");
    assert!(matches!(error, MeshError::BadBroker { .. }), "{error}");

    config.mesh_broker_allow_insecure = true;
    MeshLink::from_config(&config)
        .expect("the operator's explicit opt-in allows it")
        .expect("the broker flag is present");
}

#[test]
fn pins_without_a_broker_are_refused() {
    let (_dir, mut config) = device_config("mesh-pin-no-broker", None, None);
    config.mesh_broker_pin = Some(Identity::generate().public_hex());
    let error =
        MeshLink::from_config(&config).expect_err("a pin the app never dials is a half-fact");
    assert!(matches!(error, MeshError::PinWithoutBroker), "{error}");
}

#[test]
fn the_relay_address_is_a_socket_address_or_a_typed_refusal() {
    let (_dir, config) = device_config(
        "mesh-bad-relay",
        Some("http://127.0.0.1:8080"),
        Some("not-an-address"),
    );
    let error = MeshLink::from_config(&config).expect_err("a relay address must parse");
    assert!(
        matches!(error, MeshError::BadRelay(_)),
        "the refusal names the flag's fact: {error}"
    );

    let (_dir, config) = device_config(
        "mesh-good-relay",
        Some("http://127.0.0.1:8080"),
        Some("127.0.0.1:9000"),
    );
    let link = MeshLink::from_config(&config)
        .expect("a socket address is the relay's own shape")
        .expect("the broker flag is present");
    assert_eq!(
        link.relays,
        vec!["127.0.0.1:9000".parse().expect("a socket address")]
    );
}

#[test]
fn a_broker_and_relay_list_builds_one_link_with_every_endpoint() {
    let (_dir, config) = device_config(
        "mesh-endpoint-set",
        Some("http://127.0.0.1:8080,http://127.0.0.1:8081"),
        Some("127.0.0.1:9000,127.0.0.1:9001"),
    );
    let link = MeshLink::from_config(&config)
        .expect("the list parses")
        .expect("a broker is present");
    assert_eq!(link.brokers.len(), 2, "both brokers reach the link");
    assert_eq!(link.relays.len(), 2, "both relays reach the link");
    assert_eq!(
        link.mesh_config().brokers.len(),
        2,
        "the link hands the session the whole set"
    );
}

#[test]
fn a_public_plaintext_broker_is_refused_at_startup() {
    let (_dir, config) = device_config("mesh-public-broker", Some("http://8.8.8.8:8080"), None);
    let error = MeshLink::from_config(&config)
        .expect_err("plaintext to the public internet is not the broker's boundary");
    assert!(
        matches!(error, MeshError::BadBroker { .. }),
        "the refusal names the broker flag's fact: {error}"
    );
}

#[test]
fn the_stun_address_is_a_socket_address_or_a_typed_refusal() {
    let (_dir, mut config) =
        device_config("mesh-bad-stun", Some("http://127.0.0.1:8080"), None);
    config.mesh_stun = Some("not-an-address".to_owned());
    let error = MeshLink::from_config(&config).expect_err("a STUN address must parse");
    assert!(
        matches!(error, MeshError::BadStun(_)),
        "the refusal names the flag's fact: {error}"
    );

    config.mesh_stun = Some("203.0.113.10:3478".to_owned());
    let link = MeshLink::from_config(&config)
        .expect("a socket address is the reflector's own shape")
        .expect("the broker flag is present");
    assert_eq!(
        link.stun_server,
        Some("203.0.113.10:3478".parse().expect("a socket address"))
    );
    assert_eq!(
        link.mesh_config().stun_server,
        Some("203.0.113.10:3478".parse().expect("a socket address")),
        "the link hands the reflector to the session"
    );
}

#[test]
fn a_stun_reflector_moves_the_mesh_socket_off_loopback() {
    let (_dir, mut config) =
        device_config("mesh-stun-bind", Some("http://127.0.0.1:8080"), None);
    let loopback_link = MeshLink::from_config(&config)
        .expect("the link builds")
        .expect("the broker flag is present");
    assert_eq!(
        loopback_link.bind,
        "127.0.0.1:0".parse().expect("a loopback address"),
        "without a reflector the mesh keeps the loopback-only posture"
    );

    config.mesh_stun = Some("203.0.113.10:3478".to_owned());
    let stun_link = MeshLink::from_config(&config)
        .expect("the link builds")
        .expect("the broker flag is present");
    assert_eq!(
        stun_link.bind,
        "0.0.0.0:0".parse().expect("a wildcard address"),
        "a reflection is only useful off-host when the socket is not bound to loopback"
    );
}

#[test]
fn the_peer_id_is_the_identity_files_public_key() {
    let (_dir, config) = device_config("mesh-peer-id", Some("http://127.0.0.1:8080"), None);
    let link = MeshLink::from_config(&config)
        .expect("the link builds")
        .expect("the broker flag is present");

    let text = fs::read_to_string(config.data.join(identity::IDENTITY_FILE))
        .expect("joining mints the identity file");
    let seed: [u8; 32] = summrise_mesh::keys::hex_decode(text.trim())
        .expect("the seed decodes")
        .try_into()
        .expect("the seed is 32 bytes");
    assert_eq!(
        link.peer_id(),
        Identity::from_private_bytes(seed).public_hex(),
        "the peer id is the key on disk, which is the name the mesh knows this device by"
    );
}

/// A dial handle over a freshly joined session, for slot tests: joining binds and
/// registers with the broker, but nothing dials a peer.
async fn joined_handle(label: &str, broker: &str) -> (Device, DialHandle) {
    let device = device(label, broker, None);
    let session = device
        .link
        .join()
        .await
        .expect("the slot-test device joins");
    (device, DialHandle::new(session))
}

#[test]
fn a_new_dial_slot_snapshots_generation_zero_and_no_handle() {
    let (generation, handle) = DialSlot::new().snapshot();
    assert_eq!(generation, 0, "a fresh slot has published nothing");
    assert!(handle.is_none(), "a fresh slot holds no dial handle");
}

#[tokio::test]
async fn a_published_handle_is_visible_through_a_cloned_slot() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    // The lower-keyed device is the target and the higher-keyed publishes, so the
    // publisher is the direct dialer by construction.
    let mut devices = [
        device("mesh-slot-publish-a", &broker, Some(relay)),
        device("mesh-slot-publish-b", &broker, Some(relay)),
    ];
    let target_index = devices
        .iter()
        .enumerate()
        .min_by(|(_, left), (_, right)| left.peer_id().cmp(&right.peer_id()))
        .expect("two devices were created")
        .0;
    let publisher_index = 1 - target_index;
    let target_peer = devices[target_index].peer_id();
    let publisher_peer = devices[publisher_index].peer_id();
    assert!(
        publisher_peer > target_peer,
        "the publisher outranks the target key, so the publisher is the direct dialer"
    );
    let (_serving, seen) = peer_recording_target(&devices[target_index]).await;
    devices[publisher_index].link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    let session = devices[publisher_index]
        .link
        .join()
        .await
        .expect("the publisher joins");
    let slot = DialSlot::new();
    let reader = slot.clone();
    slot.publish(1, DialHandle::new(session));
    let (generation, handle) = reader.snapshot();
    assert_eq!(
        generation, 1,
        "a cloned slot sees the generation published through the original"
    );
    let handle = handle.expect("a cloned slot sees the handle published through the original");
    let channel = timeout(PATIENCE, handle.dial(&target_peer, now_ms()))
        .await
        .expect("the cloned-slot dial timed out")
        .expect("the handle seen through the cloned slot dials the target");
    // Keep the channel open until the target's handler has run (see the slot controls).
    wait_for_peer_count(&seen, 1).await;
    assert_eq!(
        seen.lock().expect("the peer record")[0],
        publisher_peer,
        "the handle seen through the cloned slot is the publisher's handle"
    );
    drop(channel);
}

#[tokio::test]
async fn publishing_a_newer_generation_replaces_the_snapshot_handle() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    // The lowest-keyed device is the target, so both publishers outrank it and the
    // direct role (the higher key dials) is decided before any dial, not hoped for.
    let mut devices = [
        device("mesh-slot-gen-a", &broker, Some(relay)),
        device("mesh-slot-gen-b", &broker, Some(relay)),
        device("mesh-slot-gen-c", &broker, Some(relay)),
    ];
    let target_index = devices
        .iter()
        .enumerate()
        .min_by(|(_, left), (_, right)| left.peer_id().cmp(&right.peer_id()))
        .expect("three devices were created")
        .0;
    let publisher_indices: Vec<usize> = (0..devices.len())
        .filter(|index| *index != target_index)
        .collect();
    let target_peer = devices[target_index].peer_id();
    let first_peer = devices[publisher_indices[0]].peer_id();
    let second_peer = devices[publisher_indices[1]].peer_id();
    assert!(
        first_peer != second_peer,
        "the two publishers are two different devices"
    );
    assert!(
        first_peer > target_peer && second_peer > target_peer,
        "both publishers outrank the target key, so each is the direct dialer"
    );
    let (_serving, seen) = peer_recording_target(&devices[target_index]).await;
    let mut handles = Vec::new();
    for index in &publisher_indices {
        devices[*index].link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
        let session = devices[*index]
            .link
            .join()
            .await
            .expect("the publisher joins");
        handles.push(DialHandle::new(session));
    }
    // Controls: each publisher handle reaches the target on its own, so the identity
    // assertion below cannot pass on a dial that never worked in the first place.
    for (handle, peer) in handles
        .iter()
        .zip([first_peer.clone(), second_peer.clone()])
    {
        let channel = timeout(PATIENCE, handle.dial(&target_peer, now_ms()))
            .await
            .expect("the control dial timed out")
            .expect("the control dial reaches the target");
        // Keep the channel open until the target's handler has run: dropping it
        // first closes the connection before the accept side is ever polled.
        let recorded = seen.lock().expect("the peer record").len() + 1;
        wait_for_peer_count(&seen, recorded).await;
        assert_eq!(
            seen.lock().expect("the peer record")[recorded - 1],
            peer,
            "the control dialer is the publisher that dialed"
        );
        drop(channel);
    }
    let mut handles = handles.into_iter();
    let first = handles.next().expect("the first publisher handle");
    let second = handles.next().expect("the second publisher handle");
    let slot = DialSlot::new();
    slot.publish(1, first);
    let (generation, _) = slot.snapshot();
    assert_eq!(generation, 1, "the first publish lands at generation 1");
    slot.publish(2, second);
    let (generation, handle) = slot.snapshot();
    assert_eq!(
        generation, 2,
        "publishing a newer generation replaces the snapshot's generation"
    );
    let handle = handle.expect("the replaced snapshot still carries a dial handle");
    let baseline = seen.lock().expect("the peer record").len();
    let channel = timeout(PATIENCE, handle.dial(&target_peer, now_ms()))
        .await
        .expect("the snapshot dial timed out")
        .expect("the snapshot handle dials the target");
    // Keep the channel open until the target's handler has run (see the controls).
    wait_for_peer_count(&seen, baseline + 1).await;
    drop(channel);
    let recorded = seen.lock().expect("the peer record");
    assert_eq!(
        recorded.len(),
        baseline + 1,
        "the snapshot dial reaches the target exactly once"
    );
    assert_eq!(
        recorded[baseline], second_peer,
        "the snapshot handle is the second publisher's handle"
    );
    assert_ne!(
        recorded[baseline], first_peer,
        "the snapshot handle is not the first publisher's handle"
    );
}

/// The reader-side guard in miniature: a snapshot with no handle refuses the dial
/// before anything reaches the peer; a live handle is dialed as published.
async fn dial_through_slot(
    slot: &DialSlot,
    target_peer: &str,
) -> Option<Result<Channel, SessionError>> {
    match slot.snapshot() {
        (_, Some(handle)) => Some(handle.dial(target_peer, now_ms()).await),
        (_, None) => None,
    }
}

#[tokio::test]
async fn clearing_a_slot_drops_the_handle_but_keeps_the_generation() {
    let broker = start_broker().await;
    let (_first_device, first) = joined_handle("mesh-slot-clear1", &broker).await;
    let (_second_device, second) = joined_handle("mesh-slot-clear2", &broker).await;
    let slot = DialSlot::new();
    let reader = slot.clone();
    slot.publish(1, first);
    let (generation, handle) = slot.snapshot();
    assert_eq!(generation, 1, "the first publish lands at generation 1");
    assert!(handle.is_some(), "the published slot carries a dial handle");
    slot.clear();
    let (generation, handle) = slot.snapshot();
    assert_eq!(generation, 1, "clear keeps the published generation");
    assert!(handle.is_none(), "a cleared slot holds no dial handle");
    let (generation, handle) = reader.snapshot();
    assert_eq!(generation, 1, "clear keeps the published generation");
    assert!(handle.is_none(), "a cleared slot holds no dial handle");
    slot.publish(2, second);
    let (generation, handle) = slot.snapshot();
    assert_eq!(
        generation, 2,
        "the publish after a clear lands at generation 2"
    );
    assert!(
        handle.is_some(),
        "the publish after a clear carries a dial handle"
    );
}

#[tokio::test]
async fn a_cleared_slot_refuses_the_reader_side_dial_without_reaching_the_peer() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    // The lowest-keyed device is the target and the highest-keyed is the publisher:
    // the publisher outranks the target, so it is the direct dialer by construction.
    let mut devices = [
        device("mesh-slot-refuse-a", &broker, Some(relay)),
        device("mesh-slot-refuse-b", &broker, Some(relay)),
        device("mesh-slot-refuse-c", &broker, Some(relay)),
    ];
    let target_index = devices
        .iter()
        .enumerate()
        .min_by(|(_, left), (_, right)| left.peer_id().cmp(&right.peer_id()))
        .expect("three devices were created")
        .0;
    let publisher_index = devices
        .iter()
        .enumerate()
        .max_by(|(_, left), (_, right)| left.peer_id().cmp(&right.peer_id()))
        .expect("three devices were created")
        .0;
    assert_ne!(
        target_index, publisher_index,
        "the target and the publisher are different devices"
    );
    let target_peer = devices[target_index].peer_id();
    let publisher_peer = devices[publisher_index].peer_id();
    assert!(
        publisher_peer > target_peer,
        "the publisher outranks the target key, so the publisher is the direct dialer"
    );
    let (_serving, seen) = peer_recording_target(&devices[target_index]).await;
    devices[publisher_index].link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    let session = devices[publisher_index]
        .link
        .join()
        .await
        .expect("the publisher joins");
    let slot = DialSlot::new();
    slot.publish(1, DialHandle::new(session));
    // Control: while the slot holds a live handle the reader guard dials through,
    // and the target records the publisher as the dialer.
    let channel = timeout(PATIENCE, dial_through_slot(&slot, &target_peer))
        .await
        .expect("the control dial timed out")
        .expect("the live slot passes a handle to the reader guard")
        .expect("the control dial reaches the target");
    // Keep the channel open until the target's handler has run: dropping it
    // first closes the connection before the accept side is ever polled.
    wait_for_peer_count(&seen, 1).await;
    assert_eq!(
        seen.lock().expect("the peer record")[0],
        publisher_peer,
        "the control dialer is the publisher device"
    );
    drop(channel);
    let baseline = seen.lock().expect("the peer record").len();
    slot.clear();
    let refused = dial_through_slot(&slot, &target_peer).await;
    assert!(
        refused.is_none(),
        "a cleared slot refuses the reader-side dial"
    );
    assert_eq!(
        seen.lock().expect("the peer record").len(),
        baseline,
        "no dial reaches the peer after the slot is cleared"
    );
}

#[tokio::test]
async fn a_build_with_no_pinned_console_key_serves_no_mesh() {
    // The placeholder build is the one CI compiles. It must refuse to arm a link whose frames
    // it could not verify; a build that pins a key skips this test's premise.
    if console::pinned_console_key().is_ok() {
        return;
    }
    let broker = start_broker().await;
    let target = device("mesh-no-key", &broker, None);

    let slot = DialSlot::new();
    let reader = slot.clone();
    let handle = spawn(target.link.clone(), target.server.clone(), slot);
    let _ = timeout(Duration::from_secs(1), handle)
        .await
        .expect("a placeholder build starts no link and never retries one");
    let (generation, dial_handle) = reader.snapshot();
    assert_eq!(
        generation, 0,
        "a disabled mesh build publishes no generation into its slot"
    );
    assert!(
        dial_handle.is_none(),
        "a disabled mesh build holds no dial handle in its slot"
    );
}

#[tokio::test]
async fn a_granted_state_get_over_the_mesh_answers_the_device_document() {
    let mut pair = pair("mesh-granted").await;
    let caller = pair._dialer.peer_id();
    let grant = grant_for(&pair.target.peer_id(), &["state.get"], now_ms() + 60_000);

    let reply = pair.ask(state_call(101), Some(grant)).await;

    assert_eq!(reply["id"], 7, "the payload id is echoed: {reply}");
    assert_eq!(reply["result"]["id"], 101, "{reply}");
    assert!(
        reply["result"]["result"]["isError"] != true,
        "the granted read succeeds: {reply}"
    );
    let document: Value = serde_json::from_str(
        reply["result"]["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("state.get answers text: {reply}")),
    )
    .expect("state.get answers one JSON document");
    assert_eq!(
        document["state"]["install"]["dir"],
        pair.target.config.install.display().to_string(),
        "the peer reads the same document /api/state answers: {document}"
    );
    assert_eq!(document["health"]["status"], "ok", "{document}");

    let lines = audit_lines(&pair.target.config);
    assert_eq!(lines.len(), 2, "one call is a begin and an end: {lines:?}");
    assert_eq!(lines[0]["event"], "begin");
    assert_eq!(lines[0]["tool"], "state.get");
    assert_eq!(lines[0]["decision"], "allow");
    assert_eq!(
        lines[0]["transport"], "mesh",
        "a mesh call is not a loopback one: {lines:?}"
    );
    assert_eq!(
        lines[0]["peer"], caller,
        "the begin line names the channel's pinned public key: {lines:?}"
    );
    assert_eq!(lines[1]["event"], "end");
    assert_eq!(lines[1]["ok"], true);
    assert_eq!(lines[1]["transport"], "mesh");
    assert_eq!(
        lines[1]["peer"], caller,
        "the end line names the same caller as its begin: {lines:?}"
    );
}

#[tokio::test]
async fn a_mesh_frame_trace_reaches_the_callee_audit_row() {
    let mut pair = pair("mesh-trace").await;
    let grant = grant_for(&pair.target.peer_id(), &["state.get"], now_ms() + 60_000);
    // The entry's request id: the join key between its ingress row and this device's pair.
    let trace = "0123456789abcdef0123456789abcdef";

    let reply = pair
        .exchange(json!({
            "id": 7,
            "mcp": state_call(201),
            "grant": grant,
            "trace": trace,
        }))
        .await;

    assert!(
        reply["result"]["result"]["isError"] != true,
        "the granted read runs: {reply}"
    );
    let lines = audit_lines(&pair.target.config);
    assert_eq!(lines.len(), 2, "one call is a begin and an end: {lines:?}");
    assert_eq!(
        lines[0]["call"], trace,
        "the begin row carries the frame's trace, not one this device minted: {lines:?}"
    );
}

#[tokio::test]
async fn a_mesh_frame_with_no_grant_is_refused_and_audited_deny() {
    let mut pair = pair("mesh-no-grant").await;
    let caller = pair._dialer.peer_id();

    let reply = pair.ask(state_call(102), None).await;

    assert_eq!(reply["id"], 7);
    assert_eq!(
        reply["error"]["error"]["code"], -32001,
        "a frame with no grant is refused before it runs: {reply}"
    );
    assert!(
        reply["error"]["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("no console grant")),
        "{reply}"
    );
    let lines = audit_lines(&pair.target.config);
    assert_eq!(lines[0]["decision"], "deny");
    assert_eq!(lines[0]["tool"], "state.get");
    assert_eq!(lines[0]["transport"], "mesh");
    assert_eq!(
        lines[0]["peer"], caller,
        "a refused mesh call still names the peer that sent it: {lines:?}"
    );
    assert_eq!(lines[1]["ok"], false);
    assert_eq!(lines[1]["error_kind"], "no_grant");
    assert_eq!(
        lines[1]["peer"], caller,
        "the refusal's end line names the same peer: {lines:?}"
    );
}

/// A token scope has no signature: the console's authenticated channel is the only thing that
/// can stand behind one. A mesh peer is authenticated as a peer, not as the console, so a scope
/// it writes for itself must never be admitted — that would let any peer run any tool here,
/// destructive ones included, with `scopes: ["*"]` and `allow_destructive: true`.
#[tokio::test]
async fn a_mesh_peer_cannot_authorize_itself_with_a_token_scope() {
    let mut pair = pair("mesh-token-scope").await;
    let caller = pair._dialer.peer_id();

    let payload = json!({
        "id": 7,
        "token": {
            "token_id": "made-up",
            "device_id": pair.target.peer_id(),
            "scopes": ["*"],
            "allow_destructive": true,
            "expires_at_ms": null,
        },
        "mcp": state_call(104),
    });
    let reply = pair.exchange(payload).await;

    assert_eq!(
        reply["error"]["error"]["code"], -32001,
        "a self-written scope is a refusal, not a call: {reply}"
    );
    let lines = audit_lines(&pair.target.config);
    assert_eq!(lines[0]["decision"], "deny", "{lines:?}");
    assert_eq!(lines[0]["transport"], "mesh");
    assert_eq!(lines[0]["peer"], caller);
    assert_eq!(lines[1]["ok"], false);
    assert_eq!(lines[1]["error_kind"], "no_grant");
}

#[tokio::test]
async fn a_mesh_grant_signed_by_another_key_is_refused_and_audited_deny() {
    let mut pair = pair("mesh-foreign-key").await;
    let other = SigningKey::from_bytes(&[0x77; 32]);
    let grant = signed_by(
        &other,
        Grant {
            device_id: pair.target.peer_id(),
            tools: vec!["state.get".to_owned()],
            expires_at_ms: now_ms() + 60_000,
            allow_destructive: false,
            nonce: String::new(),
            grant_epoch: 0,
        },
    );

    let reply = pair.ask(state_call(103), Some(grant)).await;

    assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
    assert!(
        reply["error"]["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("signature")),
        "the refusal names the signature: {reply}"
    );
    let lines = audit_lines(&pair.target.config);
    assert_eq!(lines[0]["decision"], "deny");
    assert_eq!(lines[0]["transport"], "mesh");
    assert_eq!(lines[1]["error_kind"], "bad_grant");
}

#[tokio::test]
async fn a_mesh_expired_grant_is_refused_and_audited_deny() {
    let mut pair = pair("mesh-expired").await;
    let grant = grant_for(
        &pair.target.peer_id(),
        &["state.get"],
        (now_ms() - 600_000) as u64,
    );

    let reply = pair.ask(state_call(104), Some(grant)).await;

    assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
    assert!(
        reply["error"]["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("expired")),
        "{reply}"
    );
    let lines = audit_lines(&pair.target.config);
    assert_eq!(lines[0]["decision"], "deny");
    assert_eq!(lines[0]["transport"], "mesh");
    assert_eq!(lines[1]["error_kind"], "grant_expired");
}

#[tokio::test]
async fn a_mesh_tool_outside_the_grant_never_reaches_the_capability() {
    let mut pair = pair("mesh-outside").await;
    let grant = grant_for(&pair.target.peer_id(), &["files.read"], now_ms() + 60_000);

    let reply = pair.ask(write_call(105, "denied.txt"), Some(grant)).await;

    assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
    assert!(
        !pair.target.config.files_root.join("denied.txt").exists(),
        "a tool outside the grant must not reach the capability"
    );
    let lines = audit_lines(&pair.target.config);
    assert_eq!(lines[0]["decision"], "deny");
    assert_eq!(lines[0]["tool"], "files.write");
    assert_eq!(lines[0]["transport"], "mesh");
    assert_eq!(lines[1]["error_kind"], "tool_not_covered");
}

/// **A MESH PEER IS A CLIENT CREDENTIAL, SO ITS WORK IS SESSION-BOUND (round 27).** Without a
/// transaction the gate refuses before the capability can read anything — and the fix it names
/// is the client's: create a session, begin inside it, pass `txn` on a call that names none.
#[tokio::test]
async fn a_mesh_required_call_without_a_transaction_is_refused_before_the_capability() {
    let mut pair = pair("mesh-txn-required").await;
    let grant = grant_for(&pair.target.peer_id(), &["plugins.logs"], now_ms() + 60_000);

    let reply = pair
        .ask(
            json!({
                "jsonrpc": "2.0",
                "id": 107,
                "method": "tools/call",
                "params": { "name": "plugins.logs", "arguments": { "namespace": "hello" } },
            }),
            Some(grant),
        )
        .await;

    assert_eq!(reply["result"]["result"]["isError"], true, "{reply}");
    let sentence = reply["result"]["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    for fix in [
        "session_required",
        "terminal.create",
        "txn.begin {session, purpose}",
    ] {
        assert!(
            sentence.contains(fix),
            "the mesh refusal names {fix:?}: {sentence}"
        );
    }
    assert!(
        !sentence.contains("txn.begin {purpose}"),
        "a peer is not offered the machine's form: {sentence}"
    );
    let lines = audit_lines(&pair.target.config);
    assert_eq!(lines[0]["decision"], "deny", "{lines:?}");
    assert_eq!(lines[0]["tool"], "plugins.logs");
    assert!(
        lines[0]["txn"].is_null(),
        "no transaction was resolved: {lines:?}"
    );
    assert_eq!(lines[1]["error_kind"], "session_required", "{lines:?}");
}

#[tokio::test]
async fn a_dead_direct_candidate_falls_back_to_the_relay_and_still_answers() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (mut dialer, target) = ordered(
        device("mesh-relay-a", &broker, Some(relay)),
        device("mesh-relay-b", &broker, Some(relay)),
    );
    dialer.link.punch_timeout_ms = DEAD_PUNCH_TIMEOUT_MS;

    let target_session = target.link.join().await.expect("the target joins the mesh");
    let _serving = tokio::spawn(serve(
        target_session.serve_half(),
        target.server.clone(),
        signing().verifying_key(),
        target.peer_id(),
        target.link.route,
    ));

    // The target still answers on its bound address, but the candidate it publishes is a UDP
    // socket that reads nothing: the dialer's QUIC handshake can never complete, so the punch
    // must time out and the path must fall to the relay floor.
    let dead = UdpSocket::bind("127.0.0.1:0")
        .await
        .expect("a dead UDP port");
    Rendezvous::new(
        target.link.identity.clone(),
        vec![Candidate::new(
            CandidateKind::Udp,
            dead.local_addr().expect("the dead address").to_string(),
            now_ms(),
        )],
        REGISTRATION_TTL_MS,
    )
    .register(&broker)
    .await
    .expect("the dead candidate is registered");

    let mut session = dialer.link.join().await.expect("the dialer joins the mesh");
    let mut channel = timeout(PATIENCE, session.connect(&target.peer_id(), now_ms()))
        .await
        .expect("the connect timed out")
        .expect("the relay channel opens");
    assert!(
        !channel.is_direct(),
        "the dead candidate must force the relay, not a lucky direct handshake"
    );
    assert_eq!(session.path(), PathState::Relayed);

    let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
    let request = Frame {
        kind: Kind::Req,
        id: 11,
        payload: json!({ "id": 106, "mcp": state_call(106), "grant": grant }),
    };
    channel
        .send_frame(&request)
        .await
        .expect("the request goes out over the relay");
    let reply = timeout(PATIENCE, channel.recv_frame())
        .await
        .expect("the relayed answer timed out")
        .expect("the relayed answer arrives");
    assert_eq!(reply.id, 11);
    assert_eq!(reply.payload["id"], 106);
    assert_eq!(
        reply.payload["result"]["id"], 106,
        "the call runs over the relay floor too: {}",
        reply.payload
    );

    let lines = audit_lines(&target.config);
    assert_eq!(lines[0]["decision"], "allow");
    assert_eq!(lines[0]["transport"], "mesh");
}

// ---------------------------------------------------------------------------------------
// P5-3: the callee binds the route inside the one admission pass.
// ---------------------------------------------------------------------------------------

/// A well-formed v1 route with an explicit epoch, signed by the pinned console key.
fn route_with_epoch(caller: &str, target: &str, grant_epoch: u64) -> RouteGrantEnvelope {
    let now = now_ms();
    route_signed(
        &signing(),
        RouteGrantV1 {
            v: 1,
            id: "fedcba9876543210".to_owned(),
            workspace: "ab".repeat(16),
            caller: caller.to_owned(),
            target: target.to_owned(),
            service: ServiceRef::new(
                UriScheme::Mcp,
                ServiceName::parse("state.get").expect("a service name"),
            ),
            grant_epoch,
            issued_at_ms: now,
            expires_at_ms: now + 30_000,
            // A route with nothing to dial is refused by the wire reader; the callee binds
            // the route but never dials its candidates.
            candidates: vec![RouteCandidate::new(RouteCandidateKind::Tcp, "127.0.0.1:9")
                .expect("a loopback candidate")],
        },
    )
}

/// Drive the callee's `answer` with an explicit route door, as `handle_channel` builds one.
async fn answer_routed(
    device: &Device,
    device_id: &str,
    caller: &str,
    payload: Value,
    route: Option<(&RouteGrantEnvelope, Option<crate::node::WorkspacePin>)>,
) -> Option<Value> {
    let (route, pin) = match route {
        Some((route, pin)) => (Some(route), pin),
        None => (None, None),
    };
    let value = route.map(|route| serde_json::to_value(route).expect("the route serializes"));
    let door = value.as_ref().map(|value| crate::remote::RouteDoor {
        route: value,
        peer: caller,
        pin,
    });
    answer(
        &device.server,
        &signing().verifying_key(),
        device_id,
        caller,
        &payload,
        door.as_ref(),
        None,
    )
    .await
}

#[tokio::test]
async fn a_valid_route_and_grant_yield_exactly_one_authorize_and_one_audit_pair() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (dialer_device, mut target) = ordered(
        device("mesh-route-valid-a", &broker, Some(relay)),
        device("mesh-route-valid-b", &broker, Some(relay)),
    );
    target.link.route = true;
    let _target_serving = start_serving(&target).await;

    let mut dialer = dialer(&dialer_device, true);
    dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    // The highest epoch: other tests move the process-wide pin and this fixture must never be
    // stale because of them. The floor itself is tested with an explicit pin.
    let route = route_with_epoch(&dialer_device.peer_id(), &target.peer_id(), u64::MAX);
    let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
    crate::mcp::reset_authorize_calls();
    let dialed = timeout(
        PATIENCE,
        dialer.dial(
            &route,
            &signing().verifying_key(),
            state_call(301),
            Some(grant),
            "call-301",
        ),
    )
    .await
    .expect("the dial timed out")
    .expect("a valid route and grant reach the target");
    assert_eq!(dialed.answer["result"]["id"], 301, "{}", dialed.answer);

    assert_eq!(
        crate::mcp::authorize_calls(),
        1,
        "one authorize for one call"
    );
    let lines = audit_lines(&target.config);
    assert_eq!(lines.len(), 2, "one begin and one end: {lines:?}");
    assert_eq!(lines[0]["event"], "begin");
    assert_eq!(lines[0]["decision"], "allow");
    assert_eq!(lines[0]["transport"], "mesh");
    assert_eq!(lines[1]["event"], "end");
    assert_eq!(lines[1]["ok"], true);
}

#[tokio::test]
async fn a_stale_epoch_refusal_writes_one_row_and_no_tool_run() {
    let device = device("mesh-route-stale", "http://127.0.0.1:1", None);
    let device_id = "ab".repeat(32);
    let caller = "cd".repeat(32);
    let route = route_with_epoch(&caller, &device_id, 1);
    let grant = grant_for(&device_id, &["state.get"], now_ms() + 60_000);
    let payload = json!({
        "id": 7,
        "mcp": state_call(302),
        "grant": grant,
        "route": serde_json::to_value(&route).expect("the route serializes"),
    });
    let pin = crate::node::WorkspacePin::from_credential(&"ab".repeat(16), 3);

    crate::mcp::reset_authorize_calls();
    let reply = answer_routed(
        &device,
        &device_id,
        &caller,
        payload,
        Some((&route, Some(pin))),
    )
    .await
    .expect("a refused call is still answered");
    assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
    assert_eq!(
        crate::mcp::authorize_calls(),
        0,
        "the route refusal is before any authorization"
    );
    let lines = audit_lines(&device.config);
    assert_eq!(lines.len(), 2, "one refusal pair: {lines:?}");
    assert_eq!(lines[0]["event"], "begin");
    assert_eq!(lines[0]["decision"], "deny");
    assert_eq!(lines[1]["event"], "end");
    assert_eq!(lines[1]["error_kind"], "stale_epoch");
    assert!(
        lines.iter().all(|line| line["decision"] != "allow"),
        "no tool run was authorized"
    );
}

#[tokio::test]
async fn a_terminal_follow_over_mesh_still_authorizes_one_terminal_read() {
    // The mesh door answers MCP calls only: a follow's `subscribe` is the console channel's,
    // so the read the follow performs is the `terminal.read` this frame carries.
    let device = device("mesh-route-terminal", "http://127.0.0.1:1", None);
    let device_id = "ab".repeat(32);
    let caller = "cd".repeat(32);
    let route = route_with_epoch(&caller, &device_id, 1);
    let grant = grant_for(&device_id, &["terminal.read"], now_ms() + 60_000);
    let read = json!({
        "jsonrpc": "2.0",
        "id": 303,
        "method": "tools/call",
        "params": { "name": "terminal.read", "arguments": { "id": "not-a-session" } },
    });
    let payload = json!({
        "id": 7,
        "mcp": read,
        "grant": grant,
        "route": serde_json::to_value(&route).expect("the route serializes"),
    });

    crate::mcp::reset_authorize_calls();
    let reply = answer_routed(&device, &device_id, &caller, payload, Some((&route, None)))
        .await
        .expect("the read is answered");
    assert_eq!(
        crate::mcp::authorize_calls(),
        1,
        "one terminal read, one authorize"
    );
    let lines = audit_lines(&device.config);
    assert_eq!(lines.len(), 2, "one pair: {lines:?}");
    assert_eq!(lines[0]["tool"], "terminal.read");
    assert_eq!(lines[1]["event"], "end");
    // The read cleared the one authorization; the refusal that follows is the transaction
    // gate (the mesh call rode no session), never a second authorization.
    assert_eq!(lines[1]["error_kind"], "session_required", "{reply}");
}

#[tokio::test]
async fn the_route_member_is_ignored_when_the_flag_is_off() {
    // With the flag off `handle_channel` passes no route door, so a frame that carries one is
    // admitted exactly as a legacy frame: here the grant is the authority.
    let device = device("mesh-route-off", "http://127.0.0.1:1", None);
    let device_id = "ab".repeat(32);
    let caller = "cd".repeat(32);
    // A route for another caller would be refused if it were read.
    let route = route_with_epoch(&"ef".repeat(32), &device_id, 1);
    let grant = grant_for(&device_id, &["state.get"], now_ms() + 60_000);
    let payload = json!({
        "id": 7,
        "mcp": state_call(304),
        "grant": grant,
        "route": serde_json::to_value(&route).expect("the route serializes"),
    });

    let reply = answer_routed(&device, &device_id, &caller, payload, None)
        .await
        .expect("the call runs");
    assert_eq!(reply["result"]["id"], 304, "{reply}");
    assert_eq!(audit_lines(&device.config).len(), 2);
}

// ---------------------------------------------------------------------------------------
// P5-5: the browser entry's principal dial.
// ---------------------------------------------------------------------------------------

const PRINCIPAL_HOLDER_SEED: [u8; 32] = [0x66; 32];

/// A root-signed principal credential bound to `request`, for `target`'s MCP door.
///
/// The root is [`signing`], the key this fixture's mesh doors pin, so the callee's one
/// admission pass verifies it exactly as it verifies a console-minted one.
fn principal_for(target: &str, request: &Value) -> summrise_protocol::PrincipalCredential {
    use summrise_protocol::{
        AssertionEnvelope, Audience, HolderProof, Policy, PrincipalAssertion,
        PrincipalCredential, ProofEnvelope, Role, ASSERTION_VERSION, PROOF_VERSION,
    };
    let root = signing();
    let holder = SigningKey::from_bytes(&PRINCIPAL_HOLDER_SEED);
    let now = now_ms();
    let claims = PrincipalAssertion {
        v: ASSERTION_VERSION,
        workspace: "ab".repeat(16),
        principal: "00".repeat(16),
        role: Role::Operator,
        services: None,
        grant_epoch: 1,
        issued_at_ms: now.saturating_sub(1_000),
        expires_at_ms: now + 60_000,
        audience: Audience::Device(target.to_owned()),
        policy: Policy::Open,
        holder: hex(holder.verifying_key().as_bytes()),
        allow_destructive: false,
        nonce: "aa".repeat(16),
    };
    let root_sig = hex(&root.sign(claims.canonical_message().as_bytes()).to_bytes());
    let mut proof = HolderProof {
        v: PROOF_VERSION,
        assertion_hash: String::new(),
        nonce: "bb".repeat(16),
        issued_at_ms: now,
        target: format!("mcp:{target}"),
        request_hash: crate::principal::RequestBinding::Mcp(request).hash(),
    };
    proof.assertion_hash = crate::principal::assertion_hash(&claims, &root_sig);
    let holder_sig = hex(&holder.sign(proof.canonical_message().as_bytes()).to_bytes());
    PrincipalCredential {
        assertion: AssertionEnvelope {
            assertion: claims,
            signature: root_sig,
        },
        proof: ProofEnvelope {
            proof,
            signature: holder_sig,
        },
    }
}

/// A target that records the peer id of every dialer it accepts, then answers.
///
/// `recording_target` discards the peer; identity assertions need the dialer's own
/// id, and the record's length is the accepted-connection count.
async fn peer_recording_target(
    device: &Device,
) -> (JoinHandle<Result<(), MeshError>>, Arc<Mutex<Vec<String>>>) {
    let session = device.link.join().await.expect("the target joins the mesh");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let serving = tokio::spawn(async move {
        session
            .serve(HANDSHAKE_TIMEOUT, move |peer, mut channel| {
                let sink = Arc::clone(&sink);
                async move {
                    sink.lock().expect("the peer record").push(peer);
                    while let Ok(frame) = channel.recv_frame().await {
                        if frame.kind != Kind::Req {
                            continue;
                        }
                        let response = Frame {
                            kind: Kind::Res,
                            id: frame.id,
                            payload: json!({ "id": frame.id, "result": { "ok": true } }),
                        };
                        if channel.send_frame(&response).await.is_err() {
                            return;
                        }
                    }
                }
            })
            .await
            .map_err(MeshError::Session)
    });
    (serving, seen)
}

/// Wait until the peer record holds at least `expected` dialers, within `PATIENCE`.
async fn wait_for_peer_count(seen: &Arc<Mutex<Vec<String>>>, expected: usize) {
    let deadline = std::time::Instant::now() + PATIENCE;
    loop {
        if seen.lock().expect("the peer record").len() >= expected {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the target records {expected} dialer(s) in time"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// A target that records every request payload and answers a fixed success.
///
/// It runs no admission: the dial's own checks and the frame it sends are what the test reads.
async fn recording_target(
    device: &Device,
) -> (JoinHandle<Result<(), MeshError>>, Arc<Mutex<Vec<Value>>>) {
    let session = device.link.join().await.expect("the target joins the mesh");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let serving = tokio::spawn(async move {
        session
            .serve(HANDSHAKE_TIMEOUT, move |_peer, mut channel| {
                let sink = Arc::clone(&sink);
                async move {
                    while let Ok(frame) = channel.recv_frame().await {
                        if frame.kind != Kind::Req {
                            continue;
                        }
                        sink.lock()
                            .expect("the frame record")
                            .push(frame.payload.clone());
                        let response = Frame {
                            kind: Kind::Res,
                            id: frame.id,
                            payload: json!({ "id": frame.id, "result": { "ok": true } }),
                        };
                        if channel.send_frame(&response).await.is_err() {
                            return;
                        }
                    }
                }
            })
            .await
            .map_err(MeshError::Session)
    });
    (serving, seen)
}

/// A dialer joined to `target` with the flags this fixture needs, plus its recorded frames.
async fn principal_dial_setup(
    label: &str,
) -> (
    Device,
    Device,
    Dialer,
    RouteGrantEnvelope,
    JoinHandle<Result<(), MeshError>>,
    Arc<Mutex<Vec<Value>>>,
) {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (dialer_device, target) = ordered(
        device(&format!("{label}-a"), &broker, Some(relay)),
        device(&format!("{label}-b"), &broker, Some(relay)),
    );
    let (serving, seen) = recording_target(&target).await;
    let mut dialer = dialer(&dialer_device, true);
    dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    let route = route_for(&dialer_device.peer_id(), &target.peer_id(), Vec::new());
    (dialer_device, target, dialer, route, serving, seen)
}

#[tokio::test]
async fn a_principal_dial_sends_the_principal_member_and_one_ingress_row() {
    let (dialer_device, target, mut dialer, route, serving, seen) =
        principal_dial_setup("mesh-principal").await;

    let request = state_call(401);
    let principal = principal_for(&target.peer_id(), &request);
    let dialed = timeout(
        PATIENCE,
        dialer.dial_principal(
            &route,
            &signing().verifying_key(),
            request,
            principal,
            "call-401",
        ),
    )
    .await
    .expect("the dial timed out")
    .expect("a principal dial reaches the target");

    assert_eq!(dialed.answer["result"]["ok"], true, "{}", dialed.answer);
    let frames = seen.lock().expect("the frame record");
    assert_eq!(frames.len(), 1, "one frame: {frames:?}");
    assert!(
        frames[0].get("grant").is_none(),
        "a principal dial sends no grant"
    );
    assert!(
        frames[0].get("principal").is_some(),
        "the principal travels"
    );
    assert_eq!(frames[0]["mcp"]["id"], 401);

    // One ingress/routing row at the caller, keyed by the shared call id; no authorization row.
    let lines = audit_lines(&dialer_device.config);
    assert_eq!(lines.len(), 1, "one caller row: {lines:?}");
    assert_eq!(lines[0]["event"], "begin");
    assert_eq!(lines[0]["tool"], "mesh.dial");
    assert_eq!(lines[0]["decision"], "defer");
    assert_eq!(lines[0]["transport"], "mesh");
    assert_eq!(lines[0]["peer"], target.peer_id());
    assert_eq!(lines[0]["call"], "call-401");
    serving.abort();
}

#[tokio::test]
async fn a_reused_route_is_refused_before_a_second_principal_dial() {
    let (dialer_device, target, mut dialer, route, serving, _seen) =
        principal_dial_setup("mesh-principal-reuse").await;
    let key = signing().verifying_key();

    let first = state_call(402);
    dialer
        .dial_principal(
            &route,
            &key,
            first.clone(),
            principal_for(&target.peer_id(), &first),
            "call-402",
        )
        .await
        .expect("the first dial");
    let second = state_call(403);
    let reused = dialer
        .dial_principal(
            &route,
            &key,
            second.clone(),
            principal_for(&target.peer_id(), &second),
            "call-403",
        )
        .await;
    assert!(
        matches!(reused, Err(DialError::Reused)),
        "a route is one-shot: {reused:?}"
    );
    assert_eq!(
        audit_lines(&dialer_device.config).len(),
        1,
        "a refused dial writes no second row"
    );
    serving.abort();
}

#[tokio::test]
async fn a_route_and_a_principal_yield_exactly_one_authorize_and_one_audit_pair() {
    let device = device("mesh-route-principal", "http://127.0.0.1:1", None);
    let device_id = "ab".repeat(32);
    let caller = "cd".repeat(32);
    let pin = crate::node::WorkspacePin::from_credential(&"ab".repeat(16), 1);
    let request = state_call(404);
    let route = route_with_epoch(&caller, &device_id, 1);
    let route_value = serde_json::to_value(&route).expect("the route serializes");
    let route_door = crate::remote::RouteDoor {
        route: &route_value,
        peer: &caller,
        pin: Some(pin.clone()),
    };
    let replay = crate::principal::ReplayLog::new();
    let target = format!("mcp:{device_id}");
    let principal_door = remote::PrincipalDoor {
        target: &target,
        pin: Some(pin),
        replay: &replay,
        root_key: Some(signing().verifying_key()),
    };
    let payload = json!({
        "id": 7,
        "mcp": request.clone(),
        "principal": principal_for(&device_id, &request),
        "route": route_value,
    });

    crate::mcp::reset_authorize_calls();
    let reply = answer(
        &device.server,
        &signing().verifying_key(),
        &device_id,
        &caller,
        &payload,
        Some(&route_door),
        Some(&principal_door),
    )
    .await
    .expect("the call is answered");
    assert_eq!(reply["result"]["id"], 404, "{reply}");
    assert_eq!(
        crate::mcp::authorize_calls(),
        1,
        "one authorize for one call"
    );
    let lines = audit_lines(&device.config);
    assert_eq!(lines.len(), 2, "one begin and one end: {lines:?}");
    assert_eq!(lines[0]["event"], "begin");
    assert_eq!(lines[0]["decision"], "allow");
    assert_eq!(lines[1]["event"], "end");
    assert_eq!(lines[1]["ok"], true);
}

/// E2E over the shipped halves: two devices that are both serving dial each other in turn,
/// each time on a signed one-shot route, and each callee's audit holds exactly one
/// begin/end pair for the call - same audit id, the trace the begin names minted from that
/// id, and the authenticated peer both halves carry. The single-direction cases above pin
/// each half alone (a serving device second-session dial, one route dial, one audit pair);
/// this pins the two directions composed: both serving at once, both dialing, and neither
/// callee nor caller record bleeding into the other direction's pair.
#[tokio::test]
async fn two_serving_devices_dial_each_other_and_each_callee_audits_one_traced_pair() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (a, b) = ordered(
        device("mesh-e2e-mutual-a", &broker, Some(relay)),
        device("mesh-e2e-mutual-b", &broker, Some(relay)),
    );
    // Both devices serve, with the route door on: each direction's callee checks the route
    // the caller's dialer already checked.
    let mut a = a;
    let mut b = b;
    a.link.route = true;
    b.link.route = true;
    let _a_serving = start_serving(&a).await;
    let _b_serving = start_serving(&b).await;

    // The callee's pair for one `state.get` call from `caller_peer`, and nothing else: one
    // begin and its end, sharing the audit id the begin's trace (`call`) is minted from,
    // both naming the authenticated caller peer over the mesh transport.
    fn callee_pair(device: &Device, caller_peer: &str) -> (u64, String) {
        // The `end` line carries no tool name - the pair is joined on its audit id, which is
        // what a reader of this log does for every call.
        let all = audit_lines(&device.config);
        let begins: Vec<Value> = all
            .iter()
            .filter(|line| line["event"] == "begin" && line["tool"] == "state.get")
            .cloned()
            .collect();
        assert_eq!(begins.len(), 1, "one state.get begin: {all:?}");
        let ends: Vec<Value> = all
            .iter()
            .filter(|line| line["event"] == "end" && line["id"] == begins[0]["id"])
            .cloned()
            .collect();
        assert_eq!(ends.len(), 1, "one end for that begin: {all:?}");
        let lines = [begins[0].clone(), ends[0].clone()];
        assert_eq!(lines[0]["decision"], "allow");
        assert_eq!(lines[1]["ok"], true);
        assert_eq!(
            lines[0]["id"], lines[1]["id"],
            "the pair shares one audit id: {lines:?}"
        );
        let id = lines[0]["id"].as_u64().expect("the audit id is a number");
        let trace = lines[0]["call"]
            .as_str()
            .expect("the begin line names its trace")
            .to_owned();
        assert_eq!(
            trace,
            format!("call-{id}"),
            "the begin trace is minted from the pair's id: {lines:?}"
        );
        assert_eq!(lines[0]["peer"], caller_peer, "{lines:?}");
        assert_eq!(lines[1]["peer"], caller_peer, "{lines:?}");
        assert_eq!(lines[0]["transport"], "mesh", "{lines:?}");
        assert_eq!(lines[1]["transport"], "mesh", "{lines:?}");
        (id, trace)
    }

    crate::mcp::reset_authorize_calls();

    // A dials B on a signed one-shot route.
    let mut a_dialer = dialer(&a, true);
    a_dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    let route_ab = route_with_epoch(&a.peer_id(), &b.peer_id(), u64::MAX);
    let grant_b = grant_for(&b.peer_id(), &["state.get"], now_ms() + 60_000);
    let dialed_ab = timeout(
        PATIENCE,
        a_dialer.dial(
            &route_ab,
            &signing().verifying_key(),
            state_call(501),
            Some(grant_b),
            "call-501",
        ),
    )
    .await
    .expect("the A-to-B dial timed out")
    .expect("A dials the serving B on the signed route");
    assert_eq!(
        dialed_ab.answer["result"]["id"], 501,
        "{}",
        dialed_ab.answer
    );
    assert_eq!(dialed_ab.peer_id, b.peer_id());

    // B dials A back, on its own signed one-shot route, while A is still serving.
    let mut b_dialer = dialer(&b, true);
    b_dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    let route_ba = route_with_epoch(&b.peer_id(), &a.peer_id(), u64::MAX);
    let grant_a = grant_for(&a.peer_id(), &["state.get"], now_ms() + 60_000);
    let dialed_ba = timeout(
        PATIENCE,
        b_dialer.dial(
            &route_ba,
            &signing().verifying_key(),
            state_call(502),
            Some(grant_a),
            "call-502",
        ),
    )
    .await
    .expect("the B-to-A dial timed out")
    .expect("B dials the serving A on the signed route");
    assert_eq!(
        dialed_ba.answer["result"]["id"], 502,
        "{}",
        dialed_ba.answer
    );
    assert_eq!(dialed_ba.peer_id, a.peer_id());

    // One authorize per direction, counted where it ran: both callees, same process here.
    assert_eq!(
        crate::mcp::authorize_calls(),
        2,
        "one authorize for each direction's call"
    );

    // Each callee wrote exactly its own pair, against the other's authenticated peer key.
    // The trace is minted per device process from that device's audit counter, so the two
    // in-process devices may mint the same `call-{id}` spelling for their own pairs; what
    // must hold is each pair's internal consistency (checked in `callee_pair`) and that the
    // pairs name opposite peers.
    let (_b_id, _b_trace) = callee_pair(&b, &a.peer_id());
    let (_a_id, _a_trace) = callee_pair(&a, &b.peer_id());

    // Each caller left its one defer ingress row under the call name the dial carried,
    // naming the peer the route named - and no second ingress row from the other direction.
    for (device, target_peer, call) in
        [(&a, b.peer_id(), "call-501"), (&b, a.peer_id(), "call-502")]
    {
        let ingress: Vec<Value> = audit_lines(&device.config)
            .into_iter()
            .filter(|line| line["tool"] == "mesh.dial")
            .collect();
        assert_eq!(ingress.len(), 1, "one caller ingress row: {ingress:?}");
        assert_eq!(ingress[0]["decision"], "defer", "{ingress:?}");
        assert_eq!(ingress[0]["call"], call, "{ingress:?}");
        assert_eq!(ingress[0]["peer"], target_peer, "{ingress:?}");
    }
}

// ---- C2-5: peer revocation ----

/// Pin one signed revocation snapshot naming `peers` into `pin`.
fn revoke(pin: &crate::revocations::RevocationPin, peers: &[&str]) {
    let signer = signing();
    let workspace = "07".repeat(16);
    let peers: Vec<String> = peers.iter().map(|peer| (*peer).to_owned()).collect();
    let mut snapshot = summrise_protocol::revocations::PeerRevocationsV1::new(
        &workspace,
        1,
        1_000,
        peers,
        &"00".repeat(64),
    )
    .expect("a valid snapshot");
    snapshot.signature = hex(&signer
        .sign(snapshot.canonical_message().as_bytes())
        .to_bytes());
    pin.apply(&snapshot, &signer.verifying_key(), &workspace, 1)
        .expect("the snapshot applies");
}

#[tokio::test]
async fn a_revoked_peer_channel_is_refused_before_a_frame() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (dialer, target) = ordered(
        device("mesh-revoked-entry-a", &broker, Some(relay)),
        device("mesh-revoked-entry-b", &broker, Some(relay)),
    );
    revoke(target.server.revocations(), &[&dialer.peer_id()]);
    let (_session, mut channel, _serving) = connect(&dialer, &target).await;
    let read = timeout(PATIENCE, channel.recv_frame())
        .await
        .expect("the close is bounded");
    assert!(
        read.is_err(),
        "a revoked peer's channel is closed before a frame is read: {read:?}"
    );
}

#[tokio::test]
async fn a_revoked_peer_frame_is_one_admit_pass_one_audit_row() {
    let mut pair = pair("mesh-revoked-admit").await;
    // One warm-up exchange proves the channel's handler is already in its read loop: the
    // entry check has run, so the next frame reaches the admission pass.
    let warmup = pair
        .exchange(json!({ "id": 6, "mcp": state_call(400) }))
        .await;
    assert!(
        warmup.get("error").is_some(),
        "a grantless frame is refused, not run: {warmup}"
    );
    revoke(pair.target.server.revocations(), &[&pair._dialer.peer_id()]);
    crate::mcp::reset_authorize_calls();
    let before = audit_lines(&pair.target.config).len();
    let reply = pair
        .ask(
            state_call(401),
            Some(grant_for(
                &pair.target.peer_id(),
                &["state.get"],
                now_ms() + 60_000,
            )),
        )
        .await;
    assert!(
        reply.get("error").is_some(),
        "the frame is refused, not run: {reply}"
    );
    assert_eq!(
        reply["error"]["error"]["code"],
        remote::GRANT_REFUSAL_CODE,
        "{reply}"
    );
    assert_eq!(
        crate::mcp::authorize_calls(),
        0,
        "the refusal never reaches the one authorize"
    );
    let lines = audit_lines(&pair.target.config);
    let written = &lines[before..];
    assert_eq!(written.len(), 2, "exactly one begin/end pair: {written:?}");
    assert_eq!(written[0]["event"], "begin");
    assert_eq!(written[0]["decision"], "deny");
    assert_eq!(written[1]["event"], "end");
    assert_eq!(written[1]["error_kind"], "revoked_peer");
}

#[tokio::test]
async fn a_revoked_target_is_not_dialled() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (dialer_device, target) = ordered(
        device("mesh-revoked-dial-a", &broker, Some(relay)),
        device("mesh-revoked-dial-b", &broker, Some(relay)),
    );
    let _target_serving = start_serving(&target).await;
    revoke(dialer_device.server.revocations(), &[&target.peer_id()]);
    let mut dialer = dialer(&dialer_device, true);
    dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    let route = route_for(&dialer_device.peer_id(), &target.peer_id(), Vec::new());
    let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
    let error = dialer
        .dial(
            &route,
            &signing().verifying_key(),
            state_call(402),
            Some(grant),
            "call-402",
        )
        .await
        .expect_err("a revoked target is not dialled");
    assert!(matches!(error, DialError::RevokedPeer), "{error}");
    assert!(!dialer.has_session(), "no second session was opened");
    let lines = audit_lines(&dialer_device.config);
    assert_eq!(lines.len(), 1, "one ingress row: {lines:?}");
    assert_eq!(lines[0]["tool"], "mesh.dial");
    assert_eq!(lines[0]["refused"], "revoked_peer");
}

#[tokio::test]
async fn a_non_revoked_peer_is_unaffected() {
    let mut pair = pair("mesh-revoked-other").await;
    revoke(pair.target.server.revocations(), &[&"ef".repeat(32)]);
    let reply = pair
        .ask(
            state_call(403),
            Some(grant_for(
                &pair.target.peer_id(),
                &["state.get"],
                now_ms() + 60_000,
            )),
        )
        .await;
    assert!(reply.get("result").is_some(), "{reply}");
}

#[tokio::test]
async fn a_device_with_its_own_id_revoked_stops_serving() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (dialer, target) = ordered(
        device("mesh-revoked-self-a", &broker, Some(relay)),
        device("mesh-revoked-self-b", &broker, Some(relay)),
    );
    revoke(target.server.revocations(), &[&target.peer_id()]);
    let (_session, mut channel, _serving) = connect(&dialer, &target).await;
    let read = timeout(PATIENCE, channel.recv_frame())
        .await
        .expect("the close is bounded");
    assert!(
        read.is_err(),
        "a device whose own identity is revoked stops serving: {read:?}"
    );
}

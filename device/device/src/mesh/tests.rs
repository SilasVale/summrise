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

mod caller_dial;
mod config;
mod dial_slot;
mod events;
mod grants;
mod group;
mod principal;
mod read;
mod revocation;
mod route_bind;
mod stream;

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
        hub_origin: None,
        mesh_broker: broker.map(str::to_owned),
        mesh_relay: relay.map(str::to_owned),
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: false,
        role: crate::config::RoleConfig::default(),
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
fn route_for(caller: &str, target: &str, candidates: Vec<RouteCandidate>) -> RouteGrantEnvelope {
    let now = now_ms();
    // A route with nothing to dial is refused by the wire reader, and the callee now binds the
    // route member unconditionally (S5 P4 retired `SUMMRISE_P5_MESH`). Tests that do not name
    // candidates still need a well-formed route: the caller reaches the target through the
    // broker lookup, so the placeholder candidate is never dialed.
    let candidates = if candidates.is_empty() {
        vec![RouteCandidate::new(RouteCandidateKind::Tcp, "127.0.0.1:9")
            .expect("a loopback candidate")]
    } else {
        candidates
    };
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

/// A dialer over `device`'s link (the dial is unconditional since S5 P4 retired `SUMMRISE_P5_DIAL`).
fn dialer(device: &Device) -> Dialer {
    let link = device.link.clone();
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

/// M5 P7 / D3: a verified control-only frame confirms the pin and is admitted as control — the
/// mesh answer writes no answer, no refusal row and no journal row. A forged fact is still
/// refused (error answer plus its refusal row) and confirms nothing.
#[test]
fn a_control_only_frame_writes_no_refusal_row_and_a_forged_one_still_refuses() {
    use summrise_protocol::ControlStateV1;

    let _guard = crate::node::EPOCH_TEST_LOCK.lock().expect("the epoch test");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a test runtime");
    runtime.block_on(async {
        let broker = start_broker().await;
        let target = device("control-d3", &broker, None);
        let root = signing();
        let key = root.verifying_key();
        let workspace = "07".repeat(16);
        let now = now_ms();
        let seed = |epoch| {
            crate::node::seed_pin(crate::node::WorkspacePin::from_credential(
                &workspace, epoch,
            ))
        };
        let signed = |signer: &SigningKey, epoch: u64| {
            let mut fact = ControlStateV1::new(&workspace, epoch, now, &"00".repeat(64))
                .expect("a control fact");
            fact.signature = hex(&signer.sign(fact.canonical_message().as_bytes()).to_bytes());
            json!({ "id": 0, "control": serde_json::to_value(&fact).expect("json") })
        };
        let peer = "hub-peer";
        let audit = target.config.data.join("events.jsonl");

        seed(1);
        let reply = answer(
            &target.server,
            &key,
            &target.peer_id(),
            peer,
            &signed(&root, 2),
            None,
            None,
        )
        .await;
        assert!(
            reply.is_none(),
            "a verified control-only frame gets no answer and no refusal"
        );
        let pin = crate::node::current_pin().expect("seeded");
        assert_eq!(pin.grant_epoch(), 2, "the verified fact raised the pin");
        assert!(pin.is_confirmed(), "the verified fact confirmed the pin");
        let text = fs::read_to_string(&audit).unwrap_or_default();
        assert!(
            text.trim().is_empty(),
            "D3: no refusal audit row is written for an admitted control fact: {text}"
        );

        seed(1);
        let foreign = SigningKey::from_bytes(&[0x77; 32]);
        let reply = answer(
            &target.server,
            &key,
            &target.peer_id(),
            peer,
            &signed(&foreign, 2),
            None,
            None,
        )
        .await;
        assert!(
            reply.is_some(),
            "a forged control fact is still refused with an answer"
        );
        let pin = crate::node::current_pin().expect("seeded");
        assert_eq!(pin.grant_epoch(), 1, "the refused fact moved nothing");
        assert!(!pin.is_confirmed());
        let text = fs::read_to_string(&audit).unwrap_or_default();
        assert!(
            text.lines().any(|line| line.contains("\"(unknown)\"")),
            "the forged fact takes the refusal path with its audit row: {text}"
        );
    });
}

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
mod grants;
mod principal;
mod route_bind;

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
fn route_for(caller: &str, target: &str, candidates: Vec<RouteCandidate>) -> RouteGrantEnvelope {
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

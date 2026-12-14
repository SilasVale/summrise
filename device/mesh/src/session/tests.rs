use std::future::Future;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use summrise_core::mesh::PathState;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout;

use super::brokers::{poll_requests, should_log_failure, NoteDedupe, NOTE_DEDUPE_CAP};
use super::connect::{candidate_slice_ms, Lookup};
use super::relay::{choose_relay, relay_session_id, relay_set_enabled_from};
use super::*;
use crate::broker::Broker;
use crate::frame::{self, Frame, Kind};
use crate::hello::{Challenge, Hello};
use crate::relay::{RelayError, RelayServer};
use crate::rendezvous::{
    now_ms, BrokerEndpoint, BrokerTrust, Candidate, CandidateKind, ConnectRequest, RendezvousError,
};

const PATIENCE: Duration = Duration::from_secs(10);
const DIRECT_TIMEOUT_MS: u64 = 2_000;
/// Long enough for a direct attempt to fail, short enough to keep the
/// fallback test fast.
const FALLBACK_TIMEOUT_MS: u64 = 300;
/// The handshake deadline a served session uses in these tests. It is the
/// production-shaped value, not a tiny test one, because the point of the
/// stalled-connection test is that the real peer gets through well inside
/// the window a device would actually use.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

fn loopback() -> SocketAddr {
    "127.0.0.1:0".parse().expect("a loopback address")
}

/// Start a real broker on an ephemeral loopback port.
async fn start_broker() -> String {
    let listener = TcpListener::bind(loopback())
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

/// A broker that answers `POST /register` (so a session can join) and
/// never answers anything else. It holds the connection open, so a lookup
/// times out at its transport bound instead of being refused.
async fn start_stalling_broker() -> String {
    let listener = TcpListener::bind(loopback())
        .await
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                continue;
            };
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buffer = [0u8; 4096];
                let header_end = loop {
                    let read = match stream.read(&mut buffer).await {
                        Ok(0) | Err(_) => return,
                        Ok(read) => read,
                    };
                    request.extend_from_slice(&buffer[..read]);
                    if let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                        break end + 4;
                    }
                };
                let head = String::from_utf8_lossy(&request[..header_end]).to_ascii_lowercase();
                let content_length = head
                    .lines()
                    .find_map(|line| {
                        line.strip_prefix("content-length:")
                            .and_then(|value| value.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                while request.len() < header_end + content_length {
                    let read = match stream.read(&mut buffer).await {
                        Ok(0) | Err(_) => return,
                        Ok(read) => read,
                    };
                    request.extend_from_slice(&buffer[..read]);
                }
                if request.starts_with(b"POST /register ") {
                    let _ = stream
                        .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                        .await;
                } else {
                    // Never answer. Holding the stream open is what makes
                    // the client's own bound the only way out.
                    tokio::time::sleep(Duration::from_secs(60)).await;
                }
            });
        }
    });
    format!("http://{address}")
}

/// Start a real relay on an ephemeral loopback port.
async fn start_relay() -> SocketAddr {
    let server = RelayServer::bind(loopback(), Duration::from_secs(5))
        .await
        .expect("a relay");
    let address = server.local_addr();
    tokio::spawn(async move { server.run().await });
    address
}

fn config(broker: &str, relay: Option<SocketAddr>, punch_timeout_ms: u64) -> MeshConfig {
    MeshConfig {
        brokers: vec![BrokerEndpoint::parse(broker).expect("a broker endpoint")],
        relays: relay.into_iter().collect(),
        bind: loopback(),
        stun_server: None,
        punch_timeout_ms,
        lookup_timeout_ms: LOOKUP_TIMEOUT_MS,
        broker_trust: BrokerTrust::default(),
    }
}

/// The same config with an explicit relay set, in preference order.
fn config_with_relays(broker: &str, relays: Vec<SocketAddr>, punch_timeout_ms: u64) -> MeshConfig {
    MeshConfig {
        relays,
        ..config(broker, None, punch_timeout_ms)
    }
}

/// An address that refuses connections: bound once, then closed.
async fn start_dead_relay() -> SocketAddr {
    let listener = TcpListener::bind(loopback())
        .await
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    drop(listener);
    address
}

/// A fake STUN reflector: it answers one binding request with the source
/// address it saw, which is what a real reflector does.
///
/// It is a thread, not a tokio task, because `join` does the exchange on a
/// blocking socket; a task on the test's current-thread runtime would not
/// get to run until the exchange had already timed out. The thread is
/// detached and gives up after ten seconds, so a join that never asks (the
/// red half of this feature's TDD) cannot wedge the test process.
fn start_stun_reflector() -> SocketAddr {
    start_stun_reflector_with(None)
}

/// A reflector that reports `mapped` instead of the source it saw, for the
/// case where the bound address and the reflection differ.
fn start_stun_reflector_with(mapped: Option<SocketAddr>) -> SocketAddr {
    let reflector = std::net::UdpSocket::bind(loopback()).expect("a reflector");
    let address = reflector.local_addr().expect("the reflector's address");
    std::thread::spawn(move || {
        reflector
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("a read timeout on the reflector");
        let mut buffer = [0u8; 1500];
        let Ok((len, peer)) = reflector.recv_from(&mut buffer) else {
            return;
        };
        assert_eq!(len, 20, "a binding request carries no attributes");
        let transaction_id: crate::stun::TransactionId =
            buffer[8..20].try_into().expect("a transaction id");
        let response = binding_response_for(&transaction_id, mapped.unwrap_or(peer));
        let _ = reflector.send_to(&response, peer);
    });
    address
}

/// Build a binding success response for `mapped`, as a reflector would.
fn binding_response_for(
    transaction_id: &crate::stun::TransactionId,
    mapped: SocketAddr,
) -> Vec<u8> {
    let SocketAddr::V4(address) = mapped else {
        panic!("the test reflector only reflects IPv4");
    };
    let mut value = vec![0u8, 0x01];
    value.extend_from_slice(
        &(address.port() ^ (crate::stun::MAGIC_COOKIE >> 16) as u16).to_be_bytes(),
    );
    value.extend_from_slice(&(u32::from(*address.ip()) ^ crate::stun::MAGIC_COOKIE).to_be_bytes());

    let mut response = Vec::with_capacity(20 + 4 + value.len());
    response.extend_from_slice(&0x0101u16.to_be_bytes()); // binding success
    response.extend_from_slice(&((4 + value.len()) as u16).to_be_bytes());
    response.extend_from_slice(&crate::stun::MAGIC_COOKIE.to_be_bytes());
    response.extend_from_slice(transaction_id);
    response.extend_from_slice(&0x0020u16.to_be_bytes()); // XOR-MAPPED-ADDRESS
    response.extend_from_slice(&(value.len() as u16).to_be_bytes());
    response.extend_from_slice(&value);
    response
}

#[tokio::test]
async fn join_publishes_only_the_reflected_candidate_when_the_bind_is_unspecified() {
    let broker = start_broker().await;
    let reflector = start_stun_reflector();
    let identity = Identity::generate();
    let peer = identity.public_hex();
    let config = MeshConfig {
        brokers: vec![BrokerEndpoint::parse(&broker).expect("a broker endpoint")],
        relays: Vec::new(),
        bind: "0.0.0.0:0".parse().expect("a wildcard bind"),
        stun_server: Some(reflector),
        punch_timeout_ms: DIRECT_TIMEOUT_MS,
        lookup_timeout_ms: LOOKUP_TIMEOUT_MS,
        broker_trust: BrokerTrust::default(),
    };

    let session = MeshSession::join(identity, config)
        .await
        .expect("the join succeeds");

    let bound = session.endpoint.local_addr().expect("the bound address");
    assert!(
        bound.ip().is_unspecified(),
        "the fixture must bind the wildcard, got {bound}"
    );
    let reflected = SocketAddr::new(
        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        bound.port(),
    );
    assert_eq!(
        session.candidates.len(),
        1,
        "an unspecified bound address is never a candidate: {:?}",
        session.candidates
    );
    assert_eq!(
        session.candidates[0].addr,
        reflected.to_string(),
        "the reflection is the socket's own address on loopback"
    );
    assert_eq!(session.candidates[0].kind, CandidateKind::Udp);

    let published = Rendezvous::new(Identity::generate(), Vec::new(), REGISTRATION_TTL_MS)
        .lookup(&broker, &peer)
        .await
        .expect("the registration is fresh");
    assert_eq!(
        published
            .iter()
            .map(|candidate| candidate.addr.clone())
            .collect::<Vec<_>>(),
        vec![reflected.to_string()],
        "the broker holds what the session published"
    );
}

#[tokio::test]
async fn join_publishes_the_bound_address_and_a_different_reflection() {
    let broker = start_broker().await;
    let reflected: SocketAddr = "192.0.2.9:54321".parse().expect("a reflected address");
    let reflector = start_stun_reflector_with(Some(reflected));
    let config = MeshConfig {
        brokers: vec![BrokerEndpoint::parse(&broker).expect("a broker endpoint")],
        relays: Vec::new(),
        bind: loopback(),
        stun_server: Some(reflector),
        punch_timeout_ms: DIRECT_TIMEOUT_MS,
        lookup_timeout_ms: LOOKUP_TIMEOUT_MS,
        broker_trust: BrokerTrust::default(),
    };

    let session = MeshSession::join(Identity::generate(), config)
        .await
        .expect("the join succeeds");

    let bound = session.endpoint.local_addr().expect("the bound address");
    assert!(!bound.ip().is_unspecified());
    assert_eq!(
        session.candidates.len(),
        2,
        "a specified bound address and a different reflection are both candidates: {:?}",
        session.candidates
    );
    assert_eq!(session.candidates[0].addr, bound.to_string());
    assert_eq!(session.candidates[1].addr, reflected.to_string());
}

#[tokio::test]
async fn join_without_a_stun_server_publishes_only_the_bound_address() {
    let broker = start_broker().await;
    let session = MeshSession::join(
        Identity::generate(),
        config(&broker, None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the join succeeds");

    let bound = session.endpoint.local_addr().expect("the bound address");
    assert_eq!(session.candidates.len(), 1);
    assert_eq!(session.candidates[0].addr, bound.to_string());
}

#[tokio::test]
async fn a_silent_stun_server_does_not_fail_the_join() {
    let broker = start_broker().await;
    let silent = std::net::UdpSocket::bind(loopback()).expect("a silent reflector");
    let server = silent.local_addr().expect("its address");
    let config = MeshConfig {
        brokers: vec![BrokerEndpoint::parse(&broker).expect("a broker endpoint")],
        relays: Vec::new(),
        bind: "0.0.0.0:0".parse().expect("a wildcard bind"),
        stun_server: Some(server),
        punch_timeout_ms: DIRECT_TIMEOUT_MS,
        lookup_timeout_ms: LOOKUP_TIMEOUT_MS,
        broker_trust: BrokerTrust::default(),
    };

    let started = Instant::now();
    let session = MeshSession::join(Identity::generate(), config)
        .await
        .expect("a silent STUN server must not fail the join");
    let elapsed = started.elapsed();

    assert!(
        elapsed >= Duration::from_millis(1_900),
        "the join must wait out the reflector's two-second deadline, took {elapsed:?}"
    );
    // The upper bound was 2.5 s and flaked under full-workspace parallel
    // load (L2832 observed 2.79 s in an otherwise passing join): the
    // wall clock wraps the whole join, so scheduler delays anywhere in
    // it inflate the total past the STUN timeout itself. 5 s still
    // catches a join that hangs far past the reflector's 2 s deadline
    // (STUN_TIMEOUT) without punishing a merely loaded machine.
    assert!(
        elapsed < Duration::from_millis(5_000),
        "the STUN wait must not run far past two seconds, took {elapsed:?}"
    );
    assert_eq!(
        session.candidates.len(),
        1,
        "a silent reflector falls back to the local address the kernel would use to reach it: {:?}",
        session.candidates
    );
    let bound = session.endpoint.local_addr().expect("the bound address");
    assert!(bound.ip().is_unspecified());
    let expected = SocketAddr::new(
        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        bound.port(),
    );
    assert_eq!(
        session.candidates[0].addr,
        expected.to_string(),
        "the fallback is the route's local IP with the QUIC socket's own port"
    );
}

#[tokio::test]
async fn an_unspecified_bind_without_stun_publishes_no_candidates() {
    let broker = start_broker().await;
    let identity = Identity::generate();
    let peer = identity.public_hex();
    let config = MeshConfig {
        brokers: vec![BrokerEndpoint::parse(&broker).expect("a broker endpoint")],
        relays: Vec::new(),
        bind: "0.0.0.0:0".parse().expect("a wildcard bind"),
        stun_server: None,
        punch_timeout_ms: DIRECT_TIMEOUT_MS,
        lookup_timeout_ms: LOOKUP_TIMEOUT_MS,
        broker_trust: BrokerTrust::default(),
    };

    let session = MeshSession::join(identity, config)
        .await
        .expect("the join succeeds");

    assert!(
        session.candidates.is_empty(),
        "0.0.0.0 is not an address a peer can dial: {:?}",
        session.candidates
    );
    let published = Rendezvous::new(Identity::generate(), Vec::new(), REGISTRATION_TTL_MS)
        .lookup(&broker, &peer)
        .await
        .expect("the registration is fresh");
    assert!(
        published.is_empty(),
        "nothing usable is published, so the peer's punch fails and the relay is the floor"
    );
}

/// Two identities with the direct roles decided: the higher key dials, the
/// lower key accepts.
fn dialer_and_listener() -> (Identity, Identity) {
    loop {
        let first = Identity::generate();
        let second = Identity::generate();
        if first.public_bytes() > second.public_bytes() {
            return (first, second);
        }
    }
}

fn frame(kind: Kind, id: u64) -> Frame {
    Frame {
        kind,
        id,
        payload: json!({"echo": "mesh", "binary": [0, 1, 2, 255]}),
    }
}

/// A peer whose key is higher than the listener's, so it is the QUIC dialer
/// in a `serve` + `connect` pair.
fn dialer_for(listener: &PublicKey) -> Identity {
    loop {
        let identity = Identity::generate();
        if identity.public_bytes() > *listener {
            return identity;
        }
    }
}

/// Serve every frame back as a response until the peer disconnects.
async fn echo_frames(mut channel: Channel) {
    while let Ok(frame) = channel.recv_frame().await {
        let response = Frame {
            kind: Kind::Res,
            id: frame.id,
            payload: frame.payload,
        };
        if channel.send_frame(&response).await.is_err() {
            return;
        }
    }
}

/// Run `serve` in its own task. The session is shared because `serve`
/// borrows it while the test drives `connect` on the other session.
fn spawn_serve<H, Fut>(
    session: &Arc<MeshSession>,
    handler: H,
) -> JoinHandle<Result<(), SessionError>>
where
    H: Fn(String, Channel) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let session = Arc::clone(session);
    tokio::spawn(async move { session.serve(HANDSHAKE_TIMEOUT, handler).await })
}

/// The cap-taking twin of [`spawn_serve`]: a test that needs a small session cap.
fn spawn_serve_with_cap<H, Fut>(
    session: &Arc<MeshSession>,
    handler: H,
    cap: usize,
) -> JoinHandle<Result<(), SessionError>>
where
    H: Fn(String, Channel) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let session = Arc::clone(session);
    tokio::spawn(async move {
        session
            .serve_with_cap(HANDSHAKE_TIMEOUT, handler, cap)
            .await
    })
}

/// Send one request over `channel` and check the echoed response.
async fn echo_once(channel: &mut Channel, id: u64) {
    let request = frame(Kind::Req, id);
    channel
        .send_frame(&request)
        .await
        .expect("the request goes out");
    let response = timeout(PATIENCE, channel.recv_frame())
        .await
        .expect("the echo timed out")
        .expect("the echo arrives");
    assert_eq!(response.kind, Kind::Res);
    assert_eq!(response.id, id);
    assert_eq!(response.payload, request.payload);
}

#[test]
fn the_punch_budget_is_split_equally_across_candidates_with_a_floor() {
    assert_eq!(candidate_slice_ms(4_000, 2), 2_000);
    assert_eq!(candidate_slice_ms(3_000, 2), 1_500);
    assert_eq!(
        candidate_slice_ms(2_000, 3),
        MIN_CANDIDATE_SLICE_MS,
        "no candidate gets less than the floor, even from a budget too small to divide"
    );
    assert_eq!(
        candidate_slice_ms(500, 1),
        MIN_CANDIDATE_SLICE_MS,
        "a short punch budget still gives a single candidate a real handshake window"
    );
}

#[tokio::test]
async fn a_served_session_accepts_a_connect_and_echoes() {
    let broker = start_broker().await;
    let (dialer_identity, listener_identity) = dialer_and_listener();
    let dialer_peer = dialer_identity.public_hex();
    let listener_peer = listener_identity.public_hex();

    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config(&broker, None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the listener joins"),
    );
    let (seen_tx, mut seen_rx) = mpsc::unbounded_channel::<String>();
    let serve = spawn_serve(&listener, move |peer_id, channel| {
        let seen_tx = seen_tx.clone();
        async move {
            let _ = seen_tx.send(peer_id);
            echo_frames(channel).await;
        }
    });

    let mut dialer = MeshSession::join(
        dialer_identity.clone(),
        config(&broker, None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");

    let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
        .await
        .expect("the connect timed out")
        .expect("the served session accepts the dialer");

    assert!(channel.is_direct());
    assert_eq!(channel.peer(), listener_identity.public_bytes());
    assert_eq!(dialer.path(), PathState::Direct);

    let seen = timeout(PATIENCE, seen_rx.recv())
        .await
        .expect("the handler was never called")
        .expect("the handler reports the peer");
    assert_eq!(
        seen, dialer_peer,
        "the handler gets the dialer's canonical hex id"
    );

    echo_once(&mut channel, 7).await;
    serve.abort();
}

/// The entry device must serve mesh and dial a target from one identity. A second session
/// with the same key is not a workaround: broker registration and the one-shot request inbox
/// are per peer id, so the two sessions would steal each other's connect notes. The serve
/// half is detached instead, and the session itself stays free to dial.
#[tokio::test]
async fn a_serving_session_can_dial_on_the_same_identity() {
    let broker = start_broker().await;
    let (dialer_identity, listener_identity) = dialer_and_listener();
    let listener_peer = listener_identity.public_hex();

    let mut dialer = MeshSession::join(dialer_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
        .await
        .expect("the dialer joins");
    // Detaching the serve half is what leaves the session free for `connect`.
    let dialer_half = dialer.serve_half();
    let dialer_serving = tokio::spawn(async move {
        dialer_half
            .serve(HANDSHAKE_TIMEOUT, |_peer, channel| async move {
                echo_frames(channel).await;
            })
            .await
    });

    let listener = Arc::new(
        MeshSession::join(listener_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
            .await
            .expect("the listener joins"),
    );
    let listener_serving = spawn_serve(&listener, |_peer, channel| async move {
        echo_frames(channel).await;
    });

    let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
        .await
        .expect("the connect timed out")
        .expect("a session whose serve half runs elsewhere still dials");
    assert!(channel.is_direct());
    echo_once(&mut channel, 7).await;

    dialer_serving.abort();
    listener_serving.abort();
}

/// The shared half of that split: many request handlers dial through one handle while the
/// serve half runs, and the handle serializes them over the session's one path.
#[tokio::test]
async fn a_dial_handle_dials_while_the_serve_half_runs() {
    let broker = start_broker().await;
    let (dialer_identity, listener_identity) = dialer_and_listener();
    let listener_peer = listener_identity.public_hex();

    let dialer = MeshSession::join(dialer_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
        .await
        .expect("the dialer joins");
    let dialer_half = dialer.serve_half();
    let dialer_serving = tokio::spawn(async move {
        dialer_half
            .serve(HANDSHAKE_TIMEOUT, |_peer, channel| async move {
                echo_frames(channel).await;
            })
            .await
    });
    let handle = DialHandle::new(dialer);

    let listener = Arc::new(
        MeshSession::join(listener_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
            .await
            .expect("the listener joins"),
    );
    let listener_serving = spawn_serve(&listener, |_peer, channel| async move {
        echo_frames(channel).await;
    });

    // Two handlers, one handle: the second dial waits for the first path, and both work.
    let first = {
        let handle = handle.clone();
        let peer = listener_peer.clone();
        tokio::spawn(async move { handle.dial(&peer, now_ms()).await })
    };
    let first = timeout(PATIENCE, first)
        .await
        .expect("the first dial task timed out")
        .expect("the first dial task joins")
        .expect("the first dial opens");
    let second = timeout(PATIENCE, handle.dial(&listener_peer, now_ms()))
        .await
        .expect("the second dial timed out")
        .expect("the second dial opens after the first");
    drop(first);
    drop(second);

    dialer_serving.abort();
    listener_serving.abort();
}

/// A ttl longer than the broker's maximum is clamped, not refused: the join succeeds and the
/// registration lives as long as the broker allows.
#[tokio::test]
async fn a_join_clamps_a_ttl_longer_than_the_broker_allows() {
    let broker = start_broker().await;
    let (identity, _) = dialer_and_listener();
    let session = MeshSession::join_with_ttl(
        identity,
        config(&broker, None, DIRECT_TIMEOUT_MS),
        crate::broker::MAX_REGISTRATION_TTL_MS + 60_000,
        1_000,
    )
    .await
    .expect("the broker must not refuse the clamped registration");
    drop(session);
}

/// **THE CAP IS TAKEN BEFORE THE HANDSHAKE AND HELD FOR THE SESSION'S LIFE.** A dialer that
/// connects and then says nothing still occupies a served slot; the next dialer is refused, and
/// the slot frees when that handler ends.
#[tokio::test]
async fn a_serve_loop_at_its_session_cap_refuses_a_new_peer() {
    let broker = start_broker().await;
    let (first_identity, listener_identity) = dialer_and_listener();
    let listener_peer = listener_identity.public_hex();
    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config(&broker, None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the listener joins"),
    );
    // The handler holds its slot for 300 ms: a slow dialer, deterministic, with no notification
    // race between the test and the runtime.
    let serve = spawn_serve_with_cap(
        &listener,
        |_peer_id, _channel| async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
        },
        1,
    );

    let mut first = MeshSession::join(first_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
        .await
        .expect("the first dialer joins");
    let _held = timeout(PATIENCE, first.connect(&listener_peer, now_ms()))
        .await
        .expect("the first connect timed out")
        .expect("the only slot is free");

    // A SECOND identity, so the refusal is about the slot and not about reusing a session.
    let mut second = MeshSession::join(
        Identity::generate(),
        config(&broker, None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the second dialer joins");
    let refused = timeout(PATIENCE, second.connect(&listener_peer, now_ms())).await;
    assert!(
        matches!(refused, Ok(Err(_))),
        "the cap must refuse the second session: {refused:?}"
    );

    // The slot is LIVE, not a permanent refusal: once the handler returns, a new QUIC connection
    // is admitted. This probes the CAP, not the path machinery: a raw endpoint connect completes
    // only if the serve loop took the freed permit (a refusal drops the incoming before the
    // handshake).
    tokio::time::sleep(Duration::from_millis(500)).await;
    let listener_addr = listener
        .endpoint
        .local_addr()
        .expect("the listener's bound address");
    let probe = MeshEndpoint::client(Identity::generate(), loopback()).expect("a probe endpoint");
    let connected = timeout(
        PATIENCE,
        probe.connect(listener_addr, Some(listener_identity.public_bytes())),
    )
    .await
    .expect("the probe timed out");
    assert!(
        connected.is_ok(),
        "the freed slot admits a new connection: {:?}",
        connected.err()
    );
    serve.abort();
}

#[tokio::test]
async fn a_stalled_connection_is_closed_at_the_deadline_and_the_next_connect_succeeds() {
    let broker = start_broker().await;
    let (dialer_identity, listener_identity) = dialer_and_listener();
    let listener_peer = listener_identity.public_hex();
    let listener_key = listener_identity.public_bytes();

    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config(&broker, None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the listener joins"),
    );
    let serve = spawn_serve(&listener, |_peer_id, channel| echo_frames(channel));
    let listener_addr = listener
        .endpoint
        .local_addr()
        .expect("the listener's bound address");

    // A stranger completes the QUIC/TLS handshake and reads this
    // connection's challenge, then sends no hello. It holds both stream
    // halves open, so only the listener's deadline can end it.
    let stranger =
        MeshEndpoint::client(Identity::generate(), loopback()).expect("a stranger endpoint");
    let connection = timeout(
        PATIENCE,
        stranger.connect(listener_addr, Some(listener_key)),
    )
    .await
    .expect("the transport handshake timed out")
    .expect("the transport handshake completes");
    let (_send, mut recv) = timeout(HANDSHAKE_TIMEOUT, connection.accept_bi())
        .await
        .expect("the listener never opened its session stream")
        .expect("the listener opens the session stream");
    let _challenge = timeout(HANDSHAKE_TIMEOUT, frame::read(&mut recv))
        .await
        .expect("the listener's challenge timed out")
        .expect("the listener's challenge arrives");

    // The real dialer arrives while the stranger is still stalled. If the
    // accept loop waited on the stranger, this would not finish until the
    // deadline; it must finish well inside it.
    let mut dialer = MeshSession::join(
        dialer_identity.clone(),
        config(&broker, None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");
    let started = Instant::now();
    let mut channel = timeout(
        Duration::from_secs(2),
        dialer.connect(&listener_peer, now_ms()),
    )
    .await
    .expect("a stalled stranger must not block the next connection")
    .expect("the real peer gets a direct channel");
    assert!(channel.is_direct());
    assert!(
        started.elapsed() < HANDSHAKE_TIMEOUT,
        "the legitimate handshake took {:?}, which is not inside the listener's deadline",
        started.elapsed()
    );

    // The stranger is closed at that deadline rather than left hanging.
    let reason = timeout(
        HANDSHAKE_TIMEOUT + Duration::from_secs(2),
        connection.closed(),
    )
    .await
    .expect("the stalled connection was never closed");
    assert!(
        matches!(reason, quinn::ConnectionError::ApplicationClosed(_)),
        "the listener must close a stalled handshake with an application close, got {reason:?}"
    );

    echo_once(&mut channel, 21).await;
    serve.abort();
}

#[tokio::test]
async fn a_refused_hello_does_not_stop_serve() {
    let broker = start_broker().await;
    let (dialer_identity, listener_identity) = dialer_and_listener();
    let listener_peer = listener_identity.public_hex();
    let listener_key = listener_identity.public_bytes();
    let dialer_peer = dialer_identity.public_hex();

    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config(&broker, None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the listener joins"),
    );
    let serve = spawn_serve(&listener, |_peer_id, channel| echo_frames(channel));
    let listener_addr = listener
        .endpoint
        .local_addr()
        .expect("the listener's bound address");

    // The raw client names the real dialer but signs with another key, so
    // the pin resolves and the signature does not verify.
    let forger =
        MeshEndpoint::client(Identity::generate(), loopback()).expect("a forged-hello endpoint");
    let connection = timeout(PATIENCE, forger.connect(listener_addr, Some(listener_key)))
        .await
        .expect("the transport handshake timed out")
        .expect("the transport handshake completes");
    let (mut send, mut recv) = timeout(HANDSHAKE_TIMEOUT, connection.accept_bi())
        .await
        .expect("the listener never opened its session stream")
        .expect("the listener opens the session stream");
    let challenge_frame = timeout(HANDSHAKE_TIMEOUT, frame::read(&mut recv))
        .await
        .expect("the challenge timed out")
        .expect("the challenge arrives");
    let challenge = Challenge::from_frame(&challenge_frame).expect("a challenge frame");
    let binding = crate::endpoint::connection_binding(&connection)
        .expect("the live connection exports a binding");
    let forged = Hello::sign(
        &Identity::generate(),
        dialer_peer.as_str(),
        &challenge,
        &binding,
    );
    frame::write(&mut send, &forged.to_frame().expect("a hello frame"))
        .await
        .expect("the forged hello goes out");

    let reason = timeout(HANDSHAKE_TIMEOUT, connection.closed())
        .await
        .expect("the refused connection was never closed");
    assert!(
        matches!(reason, quinn::ConnectionError::ApplicationClosed(_)),
        "a bad hello must be closed, got {reason:?}"
    );

    // The refusal happened in one connection's task; the loop still serves.
    let mut dialer = MeshSession::join(
        dialer_identity.clone(),
        config(&broker, None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");
    let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
        .await
        .expect("the connect after a refused hello timed out")
        .expect("the real peer is served after a refused hello");
    assert!(channel.is_direct());
    echo_once(&mut channel, 22).await;

    serve.abort();
}

#[tokio::test]
async fn a_blackholed_first_candidate_still_opens_directly_via_the_second() {
    let broker = start_broker().await;
    let (dialer_identity, listener_identity) = dialer_and_listener();
    let listener_peer = listener_identity.public_hex();
    let listener_key = listener_identity.public_bytes();

    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config(&broker, None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the listener joins"),
    );
    let serve = spawn_serve(&listener, |_peer_id, channel| echo_frames(channel));

    let live = listener
        .endpoint
        .local_addr()
        .expect("the listener's bound address");
    // A bound UDP socket that reads nothing: QUIC's handshake packets
    // reach the kernel and go no further, so this candidate is a black
    // hole rather than a port that refuses.
    let blackhole = UdpSocket::bind(loopback())
        .await
        .expect("a bound, silent UDP socket");
    let blackhole_addr = blackhole.local_addr().expect("the silent address");
    Rendezvous::new(
        listener_identity.clone(),
        vec![
            Candidate::new(CandidateKind::Udp, blackhole_addr.to_string(), now_ms()),
            Candidate::new(CandidateKind::Udp, live.to_string(), now_ms()),
        ],
        REGISTRATION_TTL_MS,
    )
    .register(&broker)
    .await
    .expect("the two candidates are registered");

    let mut dialer = MeshSession::join(dialer_identity.clone(), config(&broker, None, 3_000))
        .await
        .expect("the dialer joins");

    let started = Instant::now();
    let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
        .await
        .expect("the two-candidate connect timed out")
        .expect("the live second candidate opens a direct channel");

    assert!(channel.is_direct());
    assert_eq!(channel.peer(), listener_key);
    assert_eq!(dialer.path(), PathState::Direct);
    assert!(
        started.elapsed() >= Duration::from_millis(MIN_CANDIDATE_SLICE_MS),
        "the blackholed first candidate must get its own slice before the \
         second is tried, not be abandoned immediately"
    );

    echo_once(&mut channel, 33).await;
    serve.abort();
    drop(blackhole);
}

#[tokio::test]
async fn a_connect_dropped_at_the_punch_does_not_wedge_the_next_one() {
    let broker = start_broker().await;
    let (dialer_identity, listener_identity) = dialer_and_listener();
    let listener_peer = listener_identity.public_hex();

    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config(&broker, None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the listener joins"),
    );
    let serve = spawn_serve(&listener, |_peer_id, channel| echo_frames(channel));
    let live = listener
        .endpoint
        .local_addr()
        .expect("the listener's bound address");

    // A bound UDP socket that reads nothing: the first connect enters the
    // punch and stays there until its future is dropped.
    let blackhole = UdpSocket::bind(loopback())
        .await
        .expect("a bound, silent UDP socket");
    Rendezvous::new(
        listener_identity.clone(),
        vec![Candidate::new(
            CandidateKind::Udp,
            blackhole
                .local_addr()
                .expect("the silent address")
                .to_string(),
            now_ms(),
        )],
        REGISTRATION_TTL_MS,
    )
    .register(&broker)
    .await
    .expect("the black hole is registered");

    let mut dialer = MeshSession::join(dialer_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
        .await
        .expect("the dialer joins");

    // `timeout` drops the connect future inside the punch — the same thing
    // a caller's own deadline does.
    let cancelled = timeout(
        Duration::from_millis(200),
        dialer.connect(&listener_peer, now_ms()),
    )
    .await;
    assert!(
        cancelled.is_err(),
        "the first connect must still be punching when it is dropped"
    );
    assert_eq!(
        dialer.path(),
        PathState::Punching,
        "the dropped attempt must have reached the punch"
    );

    // The peer is now reachable at its live address. A path that treats a
    // cancelled punch as terminal answers `Stalled(Punching)` here instead.
    Rendezvous::new(
        listener_identity,
        vec![Candidate::new(
            CandidateKind::Udp,
            live.to_string(),
            now_ms(),
        )],
        REGISTRATION_TTL_MS,
    )
    .register(&broker)
    .await
    .expect("the live candidate is registered");

    let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
        .await
        .expect("the reconnect after a cancelled punch timed out")
        .expect("a cancelled punch must not wedge the path");
    assert!(channel.is_direct());
    assert_eq!(dialer.path(), PathState::Direct);

    echo_once(&mut channel, 81).await;
    serve.abort();
    drop(blackhole);
}

#[tokio::test]
async fn serve_keeps_serving_a_second_peer_after_the_first_disconnects() {
    let broker = start_broker().await;
    let listener_identity = Identity::generate();
    let listener_peer = listener_identity.public_hex();
    let listener_key = listener_identity.public_bytes();

    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config(&broker, None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the listener joins"),
    );
    let (seen_tx, mut seen_rx) = mpsc::unbounded_channel::<String>();
    let serve = spawn_serve(&listener, move |peer_id, channel| {
        let seen_tx = seen_tx.clone();
        async move {
            let _ = seen_tx.send(peer_id);
            echo_frames(channel).await;
        }
    });

    let first_identity = dialer_for(&listener_key);
    let first_peer = first_identity.public_hex();
    let mut first_session = MeshSession::join(
        first_identity.clone(),
        config(&broker, None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the first dialer joins");
    let mut first = timeout(PATIENCE, first_session.connect(&listener_peer, now_ms()))
        .await
        .expect("the first connect timed out")
        .expect("the first peer gets a channel");
    echo_once(&mut first, 41).await;
    assert_eq!(
        timeout(PATIENCE, seen_rx.recv())
            .await
            .expect("the first handler was never called")
            .as_deref(),
        Some(first_peer.as_str())
    );
    drop(first);
    tokio::time::sleep(Duration::from_millis(50)).await;

    let second_identity = dialer_for(&listener_key);
    let second_peer = second_identity.public_hex();
    let mut second_session = MeshSession::join(
        second_identity.clone(),
        config(&broker, None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the second dialer joins");
    let mut second = timeout(PATIENCE, second_session.connect(&listener_peer, now_ms()))
        .await
        .expect("the second connect timed out")
        .expect("the second peer gets a channel after the first disconnects");
    assert!(second.is_direct());
    echo_once(&mut second, 42).await;
    assert_eq!(
        timeout(PATIENCE, seen_rx.recv())
            .await
            .expect("the second handler was never called")
            .as_deref(),
        Some(second_peer.as_str())
    );

    serve.abort();
}

#[tokio::test]
async fn a_dead_candidate_falls_back_to_the_relay_and_echoes() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (dialer_identity, listener_identity) = dialer_and_listener();
    let dialer_peer = dialer_identity.public_hex();
    let listener_peer = listener_identity.public_hex();

    let mut dialer = MeshSession::join(
        dialer_identity.clone(),
        config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");
    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
        )
        .await
        .expect("the listener joins"),
    );
    // THE SHAPE THE PRODUCT HAS: a device serves, it does not dial. The session id is random and
    // travels in the signed request, so the serving side can only learn it by consuming that
    // request — which is exactly what `serve` does. Two dialers in the same room was only ever
    // possible because the id was derivable from the keys.
    let served = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let serving = {
        let served = std::sync::Arc::clone(&served);
        spawn_serve(&listener, move |_peer, channel| {
            let served = std::sync::Arc::clone(&served);
            async move {
                let mut kept = served.lock().await;
                kept.push(channel.peer_id().to_owned());
            }
        })
    };

    // The listener still answers on its bound address, but its published
    // candidate is a UDP socket that reads nothing: the dialer's QUIC
    // handshake can never complete, so the punch must time out.
    let dead = UdpSocket::bind(loopback()).await.expect("a dead UDP port");
    Rendezvous::new(
        listener_identity.clone(),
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

    let dialer_channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
        .await
        .expect("the relay connect timed out")
        .expect("the dialer falls back to the relay");

    assert_eq!(dialer.path(), PathState::Relayed);
    assert!(!dialer_channel.is_direct());

    // The serving side joined the room named in the request and accepted the session.
    timeout(PATIENCE, async {
        loop {
            if !served.lock().await.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the listener serves the relayed session");
    assert_eq!(
        served.lock().await.first().map(String::as_str),
        Some(dialer_peer.as_str())
    );
    serving.abort();
}

#[tokio::test]
async fn a_refusing_relay_is_a_typed_error_and_counts_as_a_close() {
    let broker = start_broker().await;
    let (dialer_identity, listener_identity) = dialer_and_listener();
    let listener_peer = listener_identity.public_hex();

    // No candidates: the punch fails immediately, so the fallback is
    // ordered without spending a candidate slice. This test is about the
    // relay's accounting, not the punch's timing.
    Rendezvous::new(listener_identity, Vec::new(), REGISTRATION_TTL_MS)
        .register(&broker)
        .await
        .expect("the peer registers with no direct candidates");

    // Bind a port and drop it: connecting there is refused, not blackholed.
    let refusing = TcpListener::bind(loopback())
        .await
        .expect("a loopback listener");
    let refusing_address = refusing.local_addr().expect("the bound address");
    drop(refusing);

    let mut dialer = MeshSession::join(
        dialer_identity,
        config(&broker, Some(refusing_address), DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");

    // Each attempt is a fallback that never opened a channel. Jumping the
    // caller's clock past the stable window between attempts is what makes
    // the accounting visible: a relay marked connected before it opened
    // would look stable and reset the retry budget to 1 every time.
    let mut now = now_ms();
    for attempt in 1..=6u8 {
        let error = timeout(PATIENCE, dialer.connect(&listener_peer, now))
            .await
            .unwrap_or_else(|_| panic!("dead-relay connect {attempt} hung"))
            .expect_err("a refusing relay cannot produce a channel");
        assert!(
            matches!(
                error,
                SessionError::Relay(RelayError::Io(std::io::ErrorKind::ConnectionRefused))
            ),
            "attempt {attempt}: the refusal must stay typed, got {error:?}"
        );
        assert!(
            matches!(dialer.path(), PathState::Rendezvous | PathState::Closed),
            "attempt {attempt}: a relay that never opened must not remain the path, got {:?}",
            dialer.path()
        );
        now = now.saturating_add(STABLE_WINDOW_MS + 1_000);
    }
    assert_eq!(
        dialer.path(),
        PathState::Closed,
        "six dead-relay attempts must exhaust the budget, not reset it"
    );

    let exhausted = timeout(PATIENCE, dialer.connect(&listener_peer, now))
        .await
        .expect("the exhausted connect hung")
        .expect_err("an exhausted path cannot produce a channel");
    assert!(
        matches!(exhausted, SessionError::Exhausted),
        "expected Exhausted, got {exhausted:?}"
    );
}

#[tokio::test]
async fn a_served_session_meets_a_relayed_connect_without_connecting() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let listener_identity = Identity::generate();
    let listener_peer = listener_identity.public_hex();

    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
        )
        .await
        .expect("the listener joins"),
    );
    let (seen_tx, mut seen_rx) = mpsc::unbounded_channel::<String>();
    let serve = spawn_serve(&listener, move |peer_id, channel| {
        let seen_tx = seen_tx.clone();
        async move {
            let _ = seen_tx.send(peer_id);
            echo_frames(channel).await;
        }
    });

    // The listener still answers on its bound address, but its published
    // candidate is a UDP socket that reads nothing. The dialer's direct
    // punch must fail and fall back to the relay.
    let dead = UdpSocket::bind(loopback()).await.expect("a dead UDP port");
    let dead_addr = dead.local_addr().expect("the dead address");
    Rendezvous::new(
        listener_identity.clone(),
        vec![Candidate::new(
            CandidateKind::Udp,
            dead_addr.to_string(),
            now_ms(),
        )],
        REGISTRATION_TTL_MS,
    )
    .register(&broker)
    .await
    .expect("the dead candidate is registered");

    let dialer_identity = dialer_for(&listener_identity.public_bytes());
    let dialer_peer = dialer_identity.public_hex();
    let mut dialer = MeshSession::join(
        dialer_identity,
        config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");

    // The listener never calls `connect`: `serve` must meet the request the
    // dialer left at the broker.
    let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
        .await
        .expect("the served relay connect timed out")
        .expect("the served session meets the dialer on the relay");

    assert!(!channel.is_direct(), "there is no live direct candidate");
    assert_eq!(dialer.path(), PathState::Relayed);
    assert_eq!(channel.peer(), listener_identity.public_bytes());

    let seen = timeout(PATIENCE, seen_rx.recv())
        .await
        .expect("the relay handler was never called")
        .expect("the handler reports the dialer");
    assert_eq!(seen, dialer_peer);

    echo_once(&mut channel, 51).await;
    serve.abort();
    drop(dead);
}

#[tokio::test]
async fn a_served_session_serves_two_relayed_connects_in_a_row() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let listener_identity = Identity::generate();
    let listener_peer = listener_identity.public_hex();
    let listener_key = listener_identity.public_bytes();

    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
        )
        .await
        .expect("the listener joins"),
    );
    let (seen_tx, mut seen_rx) = mpsc::unbounded_channel::<String>();
    let serve = spawn_serve(&listener, move |peer_id, channel| {
        let seen_tx = seen_tx.clone();
        async move {
            let _ = seen_tx.send(peer_id);
            echo_frames(channel).await;
        }
    });

    let dead = UdpSocket::bind(loopback()).await.expect("a dead UDP port");
    let dead_addr = dead.local_addr().expect("the dead address");
    Rendezvous::new(
        listener_identity,
        vec![Candidate::new(
            CandidateKind::Udp,
            dead_addr.to_string(),
            now_ms(),
        )],
        REGISTRATION_TTL_MS,
    )
    .register(&broker)
    .await
    .expect("the dead candidate is registered");

    for id in [61, 62] {
        let dialer_identity = dialer_for(&listener_key);
        let dialer_peer = dialer_identity.public_hex();
        let mut dialer = MeshSession::join(
            dialer_identity,
            config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
        )
        .await
        .expect("the dialer joins");

        let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
            .await
            .unwrap_or_else(|_| panic!("the relay connect {id} timed out"))
            .unwrap_or_else(|error| panic!("the relay connect {id} failed: {error}"));
        assert!(!channel.is_direct());
        echo_once(&mut channel, id).await;
        assert_eq!(
            timeout(PATIENCE, seen_rx.recv())
                .await
                .expect("the relay handler was never called")
                .as_deref(),
            Some(dialer_peer.as_str()),
            "the serving loop must keep polling after the first relayed peer"
        );
    }

    serve.abort();
    drop(dead);
}

#[tokio::test]
async fn a_refused_relay_request_does_not_stop_the_serve_loop() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let listener_identity = Identity::generate();
    let listener_peer = listener_identity.public_hex();
    let listener_key = listener_identity.public_bytes();

    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
        )
        .await
        .expect("the listener joins"),
    );
    let (seen_tx, mut seen_rx) = mpsc::unbounded_channel::<String>();
    let serve = spawn_serve(&listener, move |peer_id, channel| {
        let seen_tx = seen_tx.clone();
        async move {
            let _ = seen_tx.send(peer_id);
            echo_frames(channel).await;
        }
    });

    // A request that names this session to itself: `for_peer` can never
    // pair a key with itself, so `serve` must refuse it and keep polling.
    let self_request = Rendezvous::new(listener_identity.clone(), Vec::new(), REGISTRATION_TTL_MS)
        .request(&broker, &listener_peer, "self-session", REQUEST_TTL_MS)
        .await
        .expect("the broker accepts a self-addressed request");
    assert_eq!(self_request.requester_id, listener_peer);

    let dead = UdpSocket::bind(loopback()).await.expect("a dead UDP port");
    let dead_addr = dead.local_addr().expect("the dead address");
    Rendezvous::new(
        listener_identity,
        vec![Candidate::new(
            CandidateKind::Udp,
            dead_addr.to_string(),
            now_ms(),
        )],
        REGISTRATION_TTL_MS,
    )
    .register(&broker)
    .await
    .expect("the dead candidate is registered");

    let dialer_identity = dialer_for(&listener_key);
    let dialer_peer = dialer_identity.public_hex();
    let mut dialer = MeshSession::join(
        dialer_identity,
        config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");
    let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
        .await
        .expect("the connect after a refused request timed out")
        .expect("the real peer is served after a refused request");
    assert!(!channel.is_direct());

    echo_once(&mut channel, 71).await;
    assert_eq!(
        timeout(PATIENCE, seen_rx.recv())
            .await
            .expect("the relay handler was never called")
            .as_deref(),
        Some(dialer_peer.as_str())
    );

    serve.abort();
    drop(dead);
}

/// The grammar: a set id is the random legacy base plus the relay it names.
#[test]
fn a_suffixed_relay_session_id_round_trips_through_the_grammar() {
    let relay: SocketAddr = "10.0.0.7:9000".parse().expect("an address");
    let id = relay_session_id(relay);
    let (base, parsed) = split_relay_session(&id);
    assert_eq!(base.len(), 32, "the base stays the legacy 32 hex: {id}");
    assert!(base.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(parsed, Some(relay));

    let legacy = "0123456789abcdef0123456789abcdef";
    assert_eq!(split_relay_session(legacy), (legacy, None));
}

/// The rollback flag: on by default, off only for the exact value `0`.
#[test]
fn the_relay_set_flag_is_on_unless_the_operator_sets_zero() {
    assert!(relay_set_enabled_from(None));
    assert!(relay_set_enabled_from(Some("1")));
    assert!(!relay_set_enabled_from(Some("0")));
}

/// A suffix outside the target's configured set is a refusal; a suffix
/// inside it is that relay; no suffix is the primary.
#[test]
fn a_target_refuses_a_relay_it_does_not_configure() {
    let primary: SocketAddr = "127.0.0.1:9000".parse().expect("an address");
    let second: SocketAddr = "127.0.0.1:9001".parse().expect("an address");
    let outside: SocketAddr = "127.0.0.1:9002".parse().expect("an address");
    let base = "0123456789abcdef0123456789abcdef";

    assert_eq!(
        target_relay(&[primary, second], &format!("{base}@{second}")),
        Some(second)
    );
    assert_eq!(
        target_relay(&[primary, second], &format!("{base}@{outside}")),
        None,
        "a target must never dial a relay it does not configure"
    );
}

#[test]
fn a_session_id_without_a_suffix_uses_the_primary() {
    let primary: SocketAddr = "127.0.0.1:9000".parse().expect("an address");
    let second: SocketAddr = "127.0.0.1:9001".parse().expect("an address");
    let legacy = "0123456789abcdef0123456789abcdef";
    assert_eq!(target_relay(&[primary, second], legacy), Some(primary));
    assert_eq!(target_relay(&[], legacy), None);
}

/// The first relay that answers a probe is chosen; the second is never
/// connected.
#[tokio::test]
async fn the_first_reachable_relay_is_chosen_without_connecting_the_second() {
    let first = start_relay().await;
    let second_listener = TcpListener::bind(loopback())
        .await
        .expect("a loopback listener");
    let second = second_listener.local_addr().expect("the bound address");
    assert_eq!(choose_relay(&[first, second], 0).await, Some(first));
    assert!(
        timeout(Duration::from_millis(100), second_listener.accept())
            .await
            .is_err(),
        "the second relay must not be probed once the first answered"
    );
}

/// A dead first relay is skipped by the probe, so the note that follows
/// names the second one.
#[tokio::test]
async fn an_unreachable_first_relay_falls_to_the_second_before_the_note_is_left() {
    let dead = start_dead_relay().await;
    let live = start_relay().await;
    assert_eq!(choose_relay(&[dead, live], 0).await, Some(live));
}

/// A relay that answers the probe but refuses the pairing is left behind:
/// the cursor advances and the next connect starts from the next relay.
#[tokio::test]
async fn a_failed_pairing_rotates_the_next_connect() {
    let broker = start_broker().await;
    let live = start_relay().await;
    // A listener that accepts and immediately closes: the probe succeeds
    // (the TCP connect does), the pairing handshake does not.
    let refusing = TcpListener::bind(loopback())
        .await
        .expect("a loopback listener");
    let refusing_address = refusing.local_addr().expect("the bound address");
    tokio::spawn(async move {
        loop {
            if let Ok((stream, _)) = refusing.accept().await {
                drop(stream);
            }
        }
    });

    let target = Identity::generate();
    Rendezvous::new(target.clone(), Vec::new(), REGISTRATION_TTL_MS)
        .register(&broker)
        .await
        .expect("the target registers");

    let mut dialer = MeshSession::join(
        Identity::generate(),
        config_with_relays(&broker, vec![refusing_address, live], FALLBACK_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");

    let error = timeout(PATIENCE, dialer.connect(&target.public_hex(), now_ms()))
        .await
        .expect("the dead pairing hung")
        .expect_err("a relay that never pairs cannot open a channel");
    assert!(
        matches!(error, SessionError::Relay(_)),
        "expected a typed relay error, got {error:?}"
    );
    assert_eq!(
        dialer.relay_cursor(),
        1,
        "the pairing failure advances the cursor"
    );
    assert_eq!(dialer.choose_relay().await, Some(live));
}

#[tokio::test]
async fn no_relay_is_still_relay_unavailable() {
    let broker = start_broker().await;
    let target = Identity::generate();
    Rendezvous::new(target.clone(), Vec::new(), REGISTRATION_TTL_MS)
        .register(&broker)
        .await
        .expect("the target registers");
    let mut dialer = MeshSession::join(
        Identity::generate(),
        config(&broker, None, FALLBACK_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");
    let error = timeout(PATIENCE, dialer.connect(&target.public_hex(), now_ms()))
        .await
        .expect("the connect hung")
        .expect_err("no relay cannot produce a channel");
    assert!(
        matches!(error, SessionError::RelayUnavailable),
        "expected RelayUnavailable, got {error:?}"
    );
}

/// Two peers with the same relay set meet on the relay the note names,
/// even when the first configured relay is dead.
#[tokio::test]
async fn two_peers_meet_on_the_relay_named_in_the_note() {
    let broker = start_broker().await;
    let dead = start_dead_relay().await;
    let live = start_relay().await;
    let relays = vec![dead, live];
    let listener_identity = Identity::generate();
    let listener_peer = listener_identity.public_hex();

    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config_with_relays(&broker, relays.clone(), FALLBACK_TIMEOUT_MS),
        )
        .await
        .expect("the listener joins"),
    );
    let (seen_tx, mut seen_rx) = mpsc::unbounded_channel::<String>();
    let serve = spawn_serve(&listener, move |peer_id, channel| {
        let seen_tx = seen_tx.clone();
        async move {
            let _ = seen_tx.send(peer_id);
            echo_frames(channel).await;
        }
    });

    // A published candidate nobody answers: the direct punch must fail so
    // the path orders the relay.
    let dead_udp = UdpSocket::bind(loopback()).await.expect("a dead UDP port");
    Rendezvous::new(
        listener_identity.clone(),
        vec![Candidate::new(
            CandidateKind::Udp,
            dead_udp.local_addr().expect("the dead address").to_string(),
            now_ms(),
        )],
        REGISTRATION_TTL_MS,
    )
    .register(&broker)
    .await
    .expect("the dead candidate is registered");

    let dialer_identity = dialer_for(&listener_identity.public_bytes());
    let dialer_peer = dialer_identity.public_hex();
    let mut dialer = MeshSession::join(
        dialer_identity,
        config_with_relays(&broker, relays, FALLBACK_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");

    let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
        .await
        .expect("the relay connect timed out")
        .expect("the pair meets on the relay named in the note");
    assert!(!channel.is_direct(), "there is no live direct candidate");
    assert_eq!(dialer.path(), PathState::Relayed);

    let seen = timeout(PATIENCE, seen_rx.recv())
        .await
        .expect("the relay handler was never called")
        .expect("the handler reports the dialer");
    assert_eq!(seen, dialer_peer);
    echo_once(&mut channel, 52).await;
    serve.abort();
    drop(dead_udp);
}

#[tokio::test]
async fn a_revoked_requester_note_takes_no_slot() {
    // The same relayed pair as above, with a caller filter that refuses everyone: the note is
    // asked about at intake and dropped before it can take a serve slot or reach the handler.
    let broker = start_broker().await;
    let dead = start_dead_relay().await;
    let live = start_relay().await;
    let relays = vec![dead, live];
    let listener_identity = Identity::generate();
    let listener_peer = listener_identity.public_hex();
    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config_with_relays(&broker, relays.clone(), FALLBACK_TIMEOUT_MS),
        )
        .await
        .expect("the listener joins"),
    );
    let (seen_tx, mut seen_rx) = mpsc::unbounded_channel::<String>();
    let asked = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&asked);
    let filter: PeerFilter = Arc::new(move |_peer: &str| {
        counter.fetch_add(1, Ordering::SeqCst);
        false
    });
    let serve = {
        let listener = Arc::clone(&listener);
        tokio::spawn(async move {
            listener
                .serve_with_filter(HANDSHAKE_TIMEOUT, filter, move |peer_id, channel| {
                    let seen_tx = seen_tx.clone();
                    async move {
                        let _ = seen_tx.send(peer_id);
                        echo_frames(channel).await;
                    }
                })
                .await
        })
    };

    // A published candidate nobody answers: the direct punch must fail so the path orders
    // the relay and the note is what the poller reads.
    let dead_udp = UdpSocket::bind(loopback()).await.expect("a dead UDP port");
    Rendezvous::new(
        listener_identity.clone(),
        vec![Candidate::new(
            CandidateKind::Udp,
            dead_udp.local_addr().expect("the dead address").to_string(),
            now_ms(),
        )],
        REGISTRATION_TTL_MS,
    )
    .register(&broker)
    .await
    .expect("the dead candidate is registered");

    let dialer_identity = dialer_for(&listener_identity.public_bytes());
    let mut dialer = MeshSession::join(
        dialer_identity,
        config_with_relays(&broker, relays, FALLBACK_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");
    // The filtered note never pairs, so the dialer's connect does not succeed; the timeout
    // is the test's bound, not the session's patience.
    let _pending = timeout(
        Duration::from_secs(3),
        dialer.connect(&listener_peer, now_ms()),
    )
    .await;
    assert!(
        asked.load(Ordering::SeqCst) >= 1,
        "the filter was asked at note intake"
    );
    assert!(
        seen_rx.try_recv().is_err(),
        "the handler never ran for a refused requester"
    );
    serve.abort();
    drop(dead_udp);
}

#[tokio::test]
async fn a_broker_that_never_answers_is_a_typed_timeout_at_the_configured_bound() {
    let broker = start_stalling_broker().await;
    let peer = Identity::generate().public_hex();
    let lookup_timeout_ms = 150;

    let mut dialer = MeshSession::join(
        Identity::generate(),
        MeshConfig {
            brokers: vec![BrokerEndpoint::parse(&broker).expect("a broker endpoint")],
            relays: Vec::new(),
            bind: loopback(),
            stun_server: None,
            punch_timeout_ms: 5_000,
            lookup_timeout_ms,
            broker_trust: BrokerTrust::default(),
        },
    )
    .await
    .expect("the stalling broker answers a registration");

    let started = Instant::now();
    let error = timeout(PATIENCE, dialer.connect(&peer, now_ms()))
        .await
        .expect("a broker that never answers must not hang a connect")
        .expect_err("a broker that never answers has no candidates");
    let elapsed = started.elapsed();

    assert!(
        matches!(error, SessionError::Rendezvous(RendezvousError::Timeout)),
        "expected a typed rendezvous timeout, got {error:?}"
    );
    assert!(
        elapsed >= Duration::from_millis(lookup_timeout_ms),
        "the lookup timed out before its configured bound: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "the lookup must use its configured {lookup_timeout_ms} ms bound, \
         not the 5 s path deadline: {elapsed:?}"
    );
    assert_eq!(
        dialer.path(),
        PathState::Rendezvous,
        "a transport timeout must not tick the path past a deadline it never reached"
    );
}

#[tokio::test]
async fn an_expired_registration_is_a_typed_error_not_a_hang() {
    let broker = start_broker().await;
    let (dialer_identity, expired_identity) = dialer_and_listener();
    let expired = expired_identity.public_hex();

    let mut dialer = MeshSession::join(dialer_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
        .await
        .expect("the dialer joins");
    // A one-millisecond ttl and a minute between refreshes: by the time the
    // dialer looks, the broker's answer is a 404.
    let _expired = MeshSession::join_with_ttl(
        expired_identity,
        config(&broker, None, DIRECT_TIMEOUT_MS),
        1,
        60_000,
    )
    .await
    .expect("the expired session joins");
    tokio::time::sleep(Duration::from_millis(20)).await;

    let error = timeout(PATIENCE, dialer.connect(&expired, now_ms()))
        .await
        .expect("connect must not hang when the lookup is a 404")
        .expect_err("an expired registration is not a peer");

    match error {
        SessionError::UnknownPeer(peer) => assert_eq!(peer, expired),
        other => panic!("expected UnknownPeer, got {other:?}"),
    }
}

#[tokio::test]
async fn a_joined_session_keeps_its_registration_fresh() {
    let broker = start_broker().await;
    let listener_identity = Identity::generate();
    let listener_peer = listener_identity.public_hex();

    let _listener = MeshSession::join_with_ttl(
        listener_identity,
        config(&broker, None, DIRECT_TIMEOUT_MS),
        200,
        50,
    )
    .await
    .expect("the listener joins");

    // Past the 200 ms ttl by 150 ms. Without the refresh task the broker
    // would answer 404; with it, the last re-signing is at most one
    // refresh period old.
    tokio::time::sleep(Duration::from_millis(350)).await;

    // Poll instead of a one-shot lookup (L3021): under full-workspace
    // parallel load the 50 ms refresh tick can be starved past the
    // 200 ms ttl, so a single lookup can land in the gap and answer 404
    // even though the refresh task is alive (the L2832 flake). The
    // refresh re-registers on every tick, so a live task republishes
    // within a tick or two and the poll sees it; a dead one never
    // republishes and the deadline below still fails the test. The
    // 350 ms sleep stays load-bearing: it puts us past the initial
    // registration's ttl, so an early Ok cannot be that registration.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let lookup = Rendezvous::new(Identity::generate(), Vec::new(), REGISTRATION_TTL_MS)
            .lookup(&broker, &listener_peer)
            .await;
        if lookup.is_ok() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the refresh task must keep the registration findable: {lookup:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// ---- C2-1: endpoint sets ----------------------------------------------------------------

/// A legacy config names one broker and at most one relay; the set is that
/// list of one, and the display helpers agree.
#[test]
fn a_legacy_single_broker_is_the_one_element_set() {
    let single = config("http://127.0.0.1:8080", None, DIRECT_TIMEOUT_MS);
    assert_eq!(single.brokers.len(), 1);
    assert_eq!(single.primary_broker().authority(), "127.0.0.1:8080");
    assert_eq!(single.primary_relay(), None);

    let relay: SocketAddr = "127.0.0.1:9000".parse().expect("an address");
    let with_relay = config("http://127.0.0.1:8080", Some(relay), DIRECT_TIMEOUT_MS);
    assert_eq!(with_relay.primary_relay(), Some(relay));
}

#[test]
fn an_empty_broker_set_is_refused_at_startup() {
    let config = MeshConfig {
        brokers: Vec::new(),
        relays: Vec::new(),
        bind: loopback(),
        stun_server: None,
        punch_timeout_ms: DIRECT_TIMEOUT_MS,
        lookup_timeout_ms: LOOKUP_TIMEOUT_MS,
        broker_trust: BrokerTrust::default(),
    };
    let error = config.validate().expect_err("a mesh needs a broker");
    assert!(matches!(error, RendezvousError::BadUrl(_)), "{error}");
}

#[test]
fn a_duplicate_broker_in_the_session_set_is_refused() {
    let endpoint = BrokerEndpoint::parse("http://127.0.0.1:8080").expect("a loopback endpoint");
    let config = MeshConfig {
        brokers: vec![endpoint.clone(), endpoint],
        relays: Vec::new(),
        bind: loopback(),
        stun_server: None,
        punch_timeout_ms: DIRECT_TIMEOUT_MS,
        lookup_timeout_ms: LOOKUP_TIMEOUT_MS,
        broker_trust: BrokerTrust::default(),
    };
    let error = config
        .validate()
        .expect_err("the same broker twice is a mistake");
    assert!(matches!(error, RendezvousError::BadUrl(_)), "{error}");
}

#[test]
fn the_debug_shape_carries_no_seed() {
    let pin = "ab".repeat(32);
    let endpoint = BrokerEndpoint::parse(&format!("https://127.0.0.1:8443#pin={pin}"))
        .expect("a pinned endpoint");
    let debug = format!("{endpoint:?}");
    assert!(
        debug.contains("pin"),
        "the pin is config, and it is shown: {debug}"
    );
    assert!(
        !debug.to_ascii_lowercase().contains("seed")
            && !debug.to_ascii_lowercase().contains("private"),
        "a debug shape never carries key material: {debug}"
    );
}

// ---- C2-3: broker failover ---------------------------------------------------------------

/// An address nothing listens on: bind a port, note it, drop the listener.
async fn a_dead_broker() -> String {
    let listener = TcpListener::bind(loopback())
        .await
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    drop(listener);
    format!("http://{address}")
}

fn config_set(brokers: &[&str], relay: Option<SocketAddr>, punch_timeout_ms: u64) -> MeshConfig {
    config_set_with_lookup(brokers, relay, punch_timeout_ms, LOOKUP_TIMEOUT_MS)
}

fn config_set_with_lookup(
    brokers: &[&str],
    relay: Option<SocketAddr>,
    punch_timeout_ms: u64,
    lookup_timeout_ms: u64,
) -> MeshConfig {
    MeshConfig {
        brokers: brokers
            .iter()
            .map(|broker| BrokerEndpoint::parse(broker).expect("a broker endpoint"))
            .collect(),
        relays: relay.into_iter().collect(),
        bind: loopback(),
        stun_server: None,
        punch_timeout_ms,
        lookup_timeout_ms,
        broker_trust: BrokerTrust::default(),
    }
}

/// Register `identity` with `addresses` at `broker`, as a peer that moved
/// would.
async fn publish_at(broker: &str, identity: &Identity, addresses: &[&str]) {
    let candidates = addresses
        .iter()
        .map(|address| Candidate::new(CandidateKind::Udp, *address, now_ms()))
        .collect();
    Rendezvous::new(identity.clone(), candidates, REGISTRATION_TTL_MS)
        .register(broker)
        .await
        .expect("the peer registers");
}

#[tokio::test]
async fn a_peer_is_registered_at_every_broker() {
    let first = start_broker().await;
    let second = start_broker().await;
    let identity = Identity::generate();
    let peer = identity.public_hex();

    let _session = MeshSession::join(
        identity,
        config_set(&[&first, &second], None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the session joins both brokers");

    for broker in [&first, &second] {
        let lookup = Rendezvous::new(Identity::generate(), Vec::new(), REGISTRATION_TTL_MS)
            .lookup(broker, &peer)
            .await;
        assert!(
            lookup.is_ok(),
            "the peer must be registered at every broker ({broker}): {lookup:?}"
        );
    }
}

#[tokio::test]
async fn one_dead_broker_does_not_fail_the_join() {
    let live = start_broker().await;
    let dead = a_dead_broker().await;

    let session = MeshSession::join(
        Identity::generate(),
        config_set(&[&live, &dead], None, DIRECT_TIMEOUT_MS),
    )
    .await;
    assert!(
        session.is_ok(),
        "one dead broker must not fail the join: {:?}",
        session.err()
    );
}

#[tokio::test]
async fn every_broker_dead_fails_the_join_with_a_typed_error() {
    let first = a_dead_broker().await;
    let second = a_dead_broker().await;

    let error = MeshSession::join(
        Identity::generate(),
        config_set(&[&first, &second], None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect_err("no broker can take the registration");
    assert!(
        matches!(error, SessionError::Rendezvous(_)),
        "expected a typed rendezvous error, got {error:?}"
    );
}

#[tokio::test]
async fn a_lookup_unions_and_dedupes_candidates_from_every_broker() {
    let first = start_broker().await;
    let second = start_broker().await;
    let dialer = MeshSession::join(
        Identity::generate(),
        config_set(&[&first, &second], None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");
    let peer_identity = Identity::generate();
    let peer = peer_identity.public_hex();
    let a = "127.0.0.1:41001";
    let b = "127.0.0.1:41002";
    let c = "127.0.0.1:41003";
    publish_at(&first, &peer_identity, &[a, b]).await;
    publish_at(&second, &peer_identity, &[b, c]).await;

    let now = now_ms();
    let found = dialer
        .lookup(&peer, now + 5_000, now)
        .await
        .expect("each broker has an answer");
    let Lookup::Candidates(addresses) = found else {
        panic!("a registered peer has candidates");
    };
    let expected: Vec<SocketAddr> = [a, b, c]
        .iter()
        .map(|address| address.parse().expect("an address"))
        .collect();
    assert_eq!(
        addresses, expected,
        "the union is deduped and the primary broker's order comes first"
    );
}

#[tokio::test]
async fn a_hit_at_one_broker_beats_an_unknown_at_another() {
    let first = start_broker().await;
    let second = start_broker().await;
    let dialer = MeshSession::join(
        Identity::generate(),
        config_set(&[&first, &second], None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");
    let peer_identity = Identity::generate();
    let peer = peer_identity.public_hex();
    publish_at(&second, &peer_identity, &["127.0.0.1:42001"]).await;

    let now = now_ms();
    let found = dialer
        .lookup(&peer, now + 5_000, now)
        .await
        .expect("the second broker knows the peer");
    let Lookup::Candidates(addresses) = found else {
        panic!("a registered peer has candidates");
    };
    assert_eq!(
        addresses,
        vec!["127.0.0.1:42001".parse().expect("an address")]
    );
}

#[tokio::test]
async fn an_unknown_everywhere_is_unknown_peer() {
    let first = start_broker().await;
    let second = start_broker().await;
    let dialer = MeshSession::join(
        Identity::generate(),
        config_set(&[&first, &second], None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");
    let peer = Identity::generate().public_hex();

    let now = now_ms();
    let error = dialer
        .lookup(&peer, now + 5_000, now)
        .await
        .expect_err("no broker knows the peer");
    assert!(
        matches!(&error, SessionError::UnknownPeer(unknown) if unknown == &peer),
        "expected UnknownPeer, got {error:?}"
    );
}

#[tokio::test]
async fn a_hung_broker_does_not_eat_the_whole_punch_deadline() {
    let live = start_broker().await;
    let hung = start_stalling_broker().await;
    let dialer = MeshSession::join(
        Identity::generate(),
        config_set_with_lookup(&[&live, &hung], None, 5_000, 150),
    )
    .await
    .expect("the stalling broker takes a registration");
    let peer_identity = Identity::generate();
    let peer = peer_identity.public_hex();
    publish_at(&live, &peer_identity, &["127.0.0.1:43001"]).await;

    let now = now_ms();
    let started = Instant::now();
    let found = dialer
        .lookup(&peer, now + 5_000, now)
        .await
        .expect("the live broker answers");
    let elapsed = started.elapsed();
    assert!(matches!(found, Lookup::Candidates(_)));
    assert!(
        elapsed < Duration::from_secs(2),
        "a hung broker must not spend the 5 s punch deadline: {elapsed:?}"
    );
}

#[tokio::test]
async fn a_path_deadline_is_preserved_with_two_hung_brokers() {
    let first = start_stalling_broker().await;
    let second = start_stalling_broker().await;
    let dialer = MeshSession::join(
        Identity::generate(),
        config_set_with_lookup(&[&first, &second], None, 300, 5_000),
    )
    .await
    .expect("the stalling brokers take a registration");
    let peer = Identity::generate().public_hex();

    let now = now_ms();
    let started = Instant::now();
    let result = dialer.lookup(&peer, now + 300, now).await;
    let elapsed = started.elapsed();
    assert!(
        matches!(result, Ok(Lookup::TimedOut)),
        "the path deadline is a TimedOut tick, not a transport error: {result:?}"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "the lookup must honour the path's deadline: {elapsed:?}"
    );
}

#[test]
fn a_failed_endpoint_is_skipped_until_its_backoff_expires() {
    let brokers = BrokerSet::new(vec![
        BrokerEndpoint::parse("http://127.0.0.1:8081").expect("an endpoint"),
        BrokerEndpoint::parse("http://127.0.0.1:8082").expect("an endpoint"),
    ]);
    let now = 1_000_000;
    assert_eq!(brokers.attempt_order(now), vec![0, 1]);

    brokers.record_failure(0, now);
    assert_eq!(
        brokers.attempt_order(now),
        vec![1],
        "a failed endpoint is skipped while its backoff runs"
    );
    assert_eq!(brokers.attempt_order(now + 999), vec![1]);
    assert_eq!(
        brokers.attempt_order(now + 1_000),
        vec![0, 1],
        "the first backoff is one second"
    );

    // The second consecutive failure doubles the wait, measured from its
    // own instant.
    brokers.record_failure(0, now + 1_000);
    assert_eq!(brokers.attempt_order(now + 2_999), vec![1]);
    assert_eq!(brokers.attempt_order(now + 3_000), vec![0, 1]);

    // The cap: a long outage never backs off past thirty seconds.
    for _ in 0..10 {
        brokers.record_failure(1, now);
    }
    assert_eq!(brokers.attempt_order(now + 29_999), vec![0]);
    assert_eq!(
        brokers.attempt_order(now + 30_000),
        vec![0, 1],
        "the backoff is capped at thirty seconds"
    );
}

#[test]
fn a_recovered_endpoint_is_used_again() {
    let brokers = BrokerSet::new(vec![
        BrokerEndpoint::parse("http://127.0.0.1:8081").expect("an endpoint"),
        BrokerEndpoint::parse("http://127.0.0.1:8082").expect("an endpoint"),
    ]);
    let now = 1_000_000;
    brokers.record_failure(0, now);
    assert_eq!(brokers.attempt_order(now), vec![1]);

    brokers.record_success(0);
    assert_eq!(
        brokers.attempt_order(now),
        vec![0, 1],
        "a success resets the endpoint's health"
    );
}

#[tokio::test]
async fn a_connect_request_is_left_at_every_reachable_broker() {
    let first = start_broker().await;
    let second = start_broker().await;
    let target_identity = Identity::generate();
    let target = target_identity.public_hex();
    for broker in [&first, &second] {
        Rendezvous::new(target_identity.clone(), Vec::new(), REGISTRATION_TTL_MS)
            .register(broker)
            .await
            .expect("the target is registered");
    }
    let dialer = MeshSession::join(
        Identity::generate(),
        config_set(&[&first, &second], None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");

    let note = dialer
        .leave_request_everywhere(&target, "the-session")
        .await
        .expect("both brokers take the note");

    for broker in [&first, &second] {
        let polled = Rendezvous::new(target_identity.clone(), Vec::new(), REGISTRATION_TTL_MS)
            .requests(broker, &target)
            .await
            .expect("the target polls its inbox");
        assert_eq!(polled.len(), 1, "one note at {broker}");
        assert_eq!(polled[0].session_id, note.session_id);
        assert_eq!(
            polled[0].sig, note.sig,
            "the same signed note at every broker, not a re-signed one"
        );
    }
}

#[test]
fn a_note_seen_twice_is_met_once() {
    let requester = Identity::generate();
    let target = Identity::generate().public_hex();
    let now = 1_000_000;
    let note = ConnectRequest::sign(
        &requester,
        target.clone(),
        "session-one",
        now,
        REQUEST_TTL_MS,
    );
    let mut dedupe = NoteDedupe::new();
    assert!(dedupe.admit(&note, now), "the first copy is met");
    assert!(
        !dedupe.admit(&note, now + 1),
        "the same note carried by a second broker is not met twice"
    );
    let other = ConnectRequest::sign(
        &requester,
        target.clone(),
        "session-two",
        now,
        REQUEST_TTL_MS,
    );
    assert!(
        dedupe.admit(&other, now + 2),
        "a different session is a different note"
    );

    // Bounded: the 257th distinct note evicts the oldest.
    for index in 0..NOTE_DEDUPE_CAP {
        let note = ConnectRequest::sign(
            &requester,
            target.clone(),
            format!("filler-{index}"),
            now,
            REQUEST_TTL_MS,
        );
        assert!(dedupe.admit(&note, now + 10));
    }
    assert!(
        dedupe.admit(&note, now + 11),
        "the oldest key was evicted, not remembered forever"
    );

    // Expired: two request ttls after it was seen, an entry is gone.
    let mut dedupe = NoteDedupe::new();
    assert!(dedupe.admit(&note, now));
    assert!(
        dedupe.admit(&note, now + 2 * REQUEST_TTL_MS),
        "an entry older than two request ttls is forgotten"
    );
}

#[tokio::test]
async fn the_poll_merges_two_brokers_inboxes_in_one_tick() {
    let first = start_broker().await;
    let second = start_broker().await;
    let target_identity = Identity::generate();
    let target = target_identity.public_hex();
    for broker in [&first, &second] {
        Rendezvous::new(target_identity.clone(), Vec::new(), REGISTRATION_TTL_MS)
            .register(broker)
            .await
            .expect("the target is registered");
    }
    let requester = Rendezvous::new(Identity::generate(), Vec::new(), REGISTRATION_TTL_MS);
    requester
        .request(&first, &target, "session-a", REQUEST_TTL_MS)
        .await
        .expect("the first note is left");
    requester
        .request(&second, &target, "session-b", REQUEST_TTL_MS)
        .await
        .expect("the second note is left");

    let brokers = BrokerSet::new(vec![
        BrokerEndpoint::parse(&first).expect("an endpoint"),
        BrokerEndpoint::parse(&second).expect("an endpoint"),
    ]);
    let polled = poll_requests(
        &Rendezvous::new(target_identity, Vec::new(), REGISTRATION_TTL_MS),
        &brokers,
        &target,
    )
    .await;
    let mut sessions: Vec<&str> = polled
        .iter()
        .map(|request| request.session_id.as_str())
        .collect();
    sessions.sort_unstable();
    assert_eq!(
        sessions,
        vec!["session-a", "session-b"],
        "one tick drains every broker's inbox"
    );
}

#[tokio::test]
async fn a_refresh_failure_at_one_endpoint_does_not_stop_the_others() {
    let live = start_broker().await;
    let dead = a_dead_broker().await;
    let identity = Identity::generate();
    let peer = identity.public_hex();

    let _session = MeshSession::join_with_ttl(
        identity,
        config_set(&[&live, &dead], None, DIRECT_TIMEOUT_MS),
        200,
        50,
    )
    .await
    .expect("the join succeeds on the live broker");
    // Past the 200 ms ttl by 150 ms: only the live endpoint's refreshes keep
    // the registration findable.
    tokio::time::sleep(Duration::from_millis(350)).await;

    // Poll as in a_joined_session_keeps_its_registration_fresh (L3021):
    // a starved refresh tick can let the 200 ms ttl lapse momentarily
    // under load, and a one-shot lookup in that gap flakes even though
    // the live endpoint's refresh is running. The deadline keeps the
    // failure mode: if the dead endpoint stopped the refresh at the
    // live one, the registration never becomes findable again.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let lookup = Rendezvous::new(Identity::generate(), Vec::new(), REGISTRATION_TTL_MS)
            .lookup(&live, &peer)
            .await;
        if lookup.is_ok() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "one failing endpoint must not stop the refresh at the others: {lookup:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[test]
fn the_endpoint_log_is_bounded() {
    let logged = (1..=1_000u32)
        .filter(|failures| should_log_failure(*failures))
        .count();
    assert!(
        logged <= 11,
        "a thousand failures must not produce a thousand lines: {logged}"
    );
    assert!(
        logged >= 10,
        "the first failure and each doubling is still reported: {logged}"
    );
}

#[tokio::test]
async fn a_single_broker_session_keeps_the_legacy_behaviour() {
    let broker = start_broker().await;
    let listener_identity = Identity::generate();
    let listener_peer = listener_identity.public_hex();
    let _listener = MeshSession::join(listener_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
        .await
        .expect("the listener joins");
    let dialer = MeshSession::join(
        Identity::generate(),
        config(&broker, None, DIRECT_TIMEOUT_MS),
    )
    .await
    .expect("the dialer joins");

    let now = now_ms();
    let found = dialer
        .lookup(&listener_peer, now + 5_000, now)
        .await
        .expect("one broker answers as it always did");
    assert!(
        matches!(found, Lookup::Candidates(_)),
        "a one-element set keeps today's answer"
    );
}

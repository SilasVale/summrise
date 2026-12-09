//! Broker failover end to end: a session with more than one broker keeps
//! joining, looking up, leaving relay notes and polling when one broker dies,
//! and a served session keeps accepting direct peers when every broker is gone.
//!
//! These are the guarantees that need real sockets: the unit tests in
//! `session.rs` prove the union, the health state and the note dedupe; this
//! file proves the session keeps working with a broker process gone.

use std::net::{SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use summrise_mesh::{
    Broker, BrokerEndpoint, BrokerTrust, Candidate, CandidateKind, Identity, MeshConfig,
    MeshEndpoint, MeshSession, RelayServer, Rendezvous, REGISTRATION_TTL_MS,
};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio::time::timeout;

const PATIENCE: Duration = Duration::from_secs(10);

fn loopback() -> SocketAddr {
    "127.0.0.1:0".parse().expect("a loopback address")
}

fn now_ms() -> u64 {
    summrise_mesh::rendezvous::now_ms()
}

/// A broker on an ephemeral loopback port that a test can stop: aborting the
/// serve task drops the listener, so the port refuses connections afterwards.
struct TestBroker {
    url: String,
    serving: JoinHandle<()>,
}

impl TestBroker {
    async fn start() -> Self {
        let listener = TcpListener::bind(loopback())
            .await
            .expect("a loopback listener");
        let address = listener.local_addr().expect("the bound address");
        let serving = tokio::spawn(async move {
            let _ = axum::serve(listener, Broker::new().router()).await;
        });
        Self {
            url: format!("http://{address}"),
            serving,
        }
    }

    fn stop(&self) {
        self.serving.abort();
    }
}

async fn start_relay() -> SocketAddr {
    let server = RelayServer::bind(loopback(), Duration::from_secs(5))
        .await
        .expect("a relay");
    let address = server.local_addr();
    tokio::spawn(async move { server.run().await });
    address
}

fn config(brokers: &[&str], relay: Option<SocketAddr>, punch_timeout_ms: u64) -> MeshConfig {
    MeshConfig {
        brokers: brokers
            .iter()
            .map(|broker| BrokerEndpoint::parse(broker).expect("a broker endpoint"))
            .collect(),
        relays: relay.into_iter().collect(),
        bind: loopback(),
        stun_server: None,
        punch_timeout_ms,
        lookup_timeout_ms: 2_000,
        broker_trust: BrokerTrust::default(),
    }
}

/// The higher key dials, the lower one accepts: the same computed rule the
/// session uses.
fn dialer_and_listener() -> (Identity, Identity) {
    loop {
        let first = Identity::generate();
        let second = Identity::generate();
        if first.public_bytes() > second.public_bytes() {
            return (first, second);
        }
    }
}

#[tokio::test]
async fn a_relay_connect_completes_with_one_broker_stopped() {
    let first = TestBroker::start().await;
    let second = TestBroker::start().await;
    let relay = start_relay().await;
    let (dialer_identity, listener_identity) = dialer_and_listener();
    let listener_peer = listener_identity.public_hex();

    // The dialer joins while both brokers are up.
    let mut dialer = MeshSession::join(
        dialer_identity,
        config(&[&first.url, &second.url], Some(relay), 300),
    )
    .await
    .expect("the dialer joins");
    let listener = Arc::new(
        MeshSession::join(
            listener_identity.clone(),
            config(&[&first.url, &second.url], Some(relay), 300),
        )
        .await
        .expect("the listener joins"),
    );

    let served = Arc::new(Mutex::new(Vec::new()));
    let serving = {
        let served = Arc::clone(&served);
        let listener = Arc::clone(&listener);
        tokio::spawn(async move {
            let _ = listener
                .serve(Duration::from_secs(5), move |_peer, channel| {
                    let served = Arc::clone(&served);
                    async move {
                        served
                            .lock()
                            .expect("the served list")
                            .push(channel.peer_id().to_owned());
                    }
                })
                .await;
        })
    };

    // Force the relay floor: republish the listener with a UDP candidate that
    // reads nothing, so the punch can never complete.
    let dead = UdpSocket::bind(loopback()).expect("a dead UDP port");
    let dead_candidate = Candidate::new(
        CandidateKind::Udp,
        dead.local_addr().expect("the dead address").to_string(),
        now_ms(),
    );
    for broker in [&first.url, &second.url] {
        Rendezvous::new(
            listener_identity.clone(),
            vec![dead_candidate.clone()],
            REGISTRATION_TTL_MS,
        )
        .register(broker)
        .await
        .expect("the dead candidate is registered");
    }

    // The PRIMARY broker dies before the dialer looks. Old code speaks to it
    // alone and the connect fails; failover answers from the second one.
    first.stop();
    tokio::time::sleep(Duration::from_millis(50)).await;

    let channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
        .await
        .expect("the relay connect timed out")
        .expect("the connect survives one dead broker");
    assert!(!channel.is_direct(), "the punch was forced to fail");

    // The serving side met it through the surviving broker's inbox.
    timeout(PATIENCE, async {
        loop {
            if !served.lock().expect("the served list").is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the listener serves the relayed session");
    drop(channel);
    serving.abort();
}

#[tokio::test]
async fn direct_serving_still_accepts_with_every_broker_stopped() {
    let first = TestBroker::start().await;
    let second = TestBroker::start().await;
    // A fixed bind address the raw dialer can knock on.
    let reserved = UdpSocket::bind(loopback()).expect("a UDP port");
    let bind = reserved.local_addr().expect("the bound address");
    drop(reserved);

    let listener_identity = Identity::generate();
    let listener_key = listener_identity.public_bytes();
    let listener = Arc::new(
        MeshSession::join(
            listener_identity,
            MeshConfig {
                bind,
                ..config(&[&first.url, &second.url], None, 5_000)
            },
        )
        .await
        .expect("the listener joins"),
    );

    let seen = Arc::new(Mutex::new(Vec::new()));
    let serving = {
        let seen = Arc::clone(&seen);
        let listener = Arc::clone(&listener);
        tokio::spawn(async move {
            let _ = listener
                .serve(Duration::from_secs(5), move |peer, _channel| {
                    let seen = Arc::clone(&seen);
                    async move {
                        seen.lock().expect("the served list").push(peer);
                    }
                })
                .await;
        })
    };

    // Every broker is gone; the serve loop must keep accepting direct peers.
    first.stop();
    second.stop();
    tokio::time::sleep(Duration::from_millis(50)).await;

    let dialer_identity = Identity::generate();
    let dialer_peer = dialer_identity.public_hex();
    let dialer = MeshEndpoint::client(dialer_identity, loopback()).expect("a client endpoint");
    let held = timeout(
        PATIENCE,
        dialer.connect_authenticated(bind, Some(listener_key), &dialer_peer),
    )
    .await
    .expect("the direct dial timed out")
    .expect("the serve loop accepts a direct peer with no broker");

    timeout(PATIENCE, async {
        loop {
            if !seen.lock().expect("the served list").is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the served handler ran");
    assert_eq!(
        seen.lock()
            .expect("the served list")
            .first()
            .map(String::as_str),
        Some(dialer_peer.as_str())
    );
    drop(held);
    serving.abort();
}

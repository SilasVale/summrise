//! The broker TLS boundary, witnessed end to end.
//!
//! Every broker here is the real one (`Broker::router` behind
//! `broker_tls::serve_tls`) and every client is the real `Rendezvous`, so the
//! certificate, the handshake, the pin check and the HTTP exchange are the
//! production ones. What the witness adds is the adversary: a rogue TLS
//! terminator between a client and the broker, a rotation, a restart and the
//! plaintext rollback.
//!
//! The broker's request counter is a middleware over its router: a zero after
//! an attack is the claim that no HTTP request reached the broker, not merely
//! that the client reported an error. Every zero assertion is paired with a
//! control that makes the same path count one, so a counter that never counts
//! cannot make the witness pass.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Request, State};
use axum::middleware::{from_fn_with_state, Next};
use axum::response::Response;
use rustls::pki_types::ServerName;
use summrise_mesh::broker_tls::serve_tls;
use summrise_mesh::endpoint::{rustls_client_config_pins, rustls_server_config_with_alpn};
use summrise_mesh::keys::hex_encode;
use summrise_mesh::{
    Broker, BrokerTrust, Candidate, CandidateKind, Identity, PublicKey, Rendezvous,
    RendezvousError, HTTP11_ALPN,
};
use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::{TlsAcceptor, TlsConnector};

const TIMEOUT: Duration = Duration::from_secs(5);

fn candidate() -> Candidate {
    Candidate::new(CandidateKind::Udp, "10.0.0.1:5000", 900)
}

fn client(identity: &Identity, trust: BrokerTrust) -> Rendezvous {
    Rendezvous::new(identity.clone(), vec![candidate()], 30_000)
        .with_timeout(TIMEOUT)
        .with_broker_trust(trust)
}

/// An `https` broker URL, with the pin only when the caller wants it in the URL.
fn broker_url(address: SocketAddr, pin: Option<&PublicKey>) -> String {
    match pin {
        Some(pin) => format!("https://{address}#pin={}", hex_encode(pin)),
        None => format!("https://{address}"),
    }
}

/// Count the HTTP requests that reach the broker's router.
async fn count_requests(
    State(count): State<Arc<AtomicUsize>>,
    request: Request,
    next: Next,
) -> Response {
    count.fetch_add(1, Ordering::SeqCst);
    next.run(request).await
}

/// A running broker and the number of requests its router has served.
struct WitnessBroker {
    address: SocketAddr,
    requests: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl WitnessBroker {
    fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }

    fn reset(&self) {
        self.requests.store(0, Ordering::SeqCst);
    }

    async fn stop(self) {
        self.task.abort();
        let _ = self.task.await;
    }
}

/// Serve the real broker over TLS on an already-bound listener.
async fn serve_tls_broker(listener: TcpListener, identity: Identity) -> WitnessBroker {
    let address = listener.local_addr().expect("the bound address");
    let requests = Arc::new(AtomicUsize::new(0));
    let router = Broker::new()
        .router()
        .layer(from_fn_with_state(requests.clone(), count_requests));
    let task = tokio::spawn(async move {
        serve_tls(listener, router, identity)
            .await
            .expect("the witness broker serves");
    });
    WitnessBroker {
        address,
        requests,
        task,
    }
}

/// Start the broker's TLS listener on an ephemeral loopback port.
async fn start_tls_broker(identity: Identity) -> WitnessBroker {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback listener");
    serve_tls_broker(listener, identity).await
}

/// Start the broker's plaintext listener on an ephemeral loopback port.
async fn start_plaintext_broker() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    tokio::spawn(async move {
        Broker::new()
            .serve(listener)
            .await
            .expect("the witness broker serves")
    });
    address
}

/// A rogue TLS terminator: it presents its own identity where the client expects
/// the broker, and optionally forwards what it reads to the real broker.
struct Rogue {
    address: SocketAddr,
    pin: PublicKey,
    forwarded: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl Rogue {
    fn forwarded(&self) -> usize {
        self.forwarded.load(Ordering::SeqCst)
    }

    async fn stop(self) {
        self.task.abort();
        let _ = self.task.await;
    }
}

/// Start the rogue terminator. With `forward_to`/`broker_pin`, a client that
/// completes the handshake has its bytes piped to the broker over TLS.
async fn start_rogue(
    identity: Identity,
    forward_to: Option<SocketAddr>,
    broker_pin: Option<PublicKey>,
) -> Rogue {
    let pin = identity.public_bytes();
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    let config =
        rustls_server_config_with_alpn(&identity, HTTP11_ALPN).expect("the rogue's TLS config");
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let forwarded = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&forwarded);
    let task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let acceptor = acceptor.clone();
            let counter = Arc::clone(&counter);
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(stream).await else {
                    return;
                };
                let (Some(target), Some(pin)) = (forward_to, broker_pin) else {
                    // The plain variant: terminate the client's TLS, answer nothing.
                    drop(tls);
                    return;
                };
                let Ok(upstream) = TcpStream::connect(target).await else {
                    return;
                };
                let Ok(config) = rustls_client_config_pins(&[pin], HTTP11_ALPN) else {
                    return;
                };
                let connector = TlsConnector::from(Arc::new(config));
                let Ok(name) = ServerName::try_from("127.0.0.1") else {
                    return;
                };
                let Ok(mut upstream) = connector.connect(name, upstream).await else {
                    return;
                };
                counter.fetch_add(1, Ordering::SeqCst);
                let _ = copy_bidirectional(&mut tls, &mut upstream).await;
            });
        }
    });
    Rogue {
        address,
        pin,
        forwarded,
        task,
    }
}

#[tokio::test]
async fn a_man_in_the_middle_cannot_impersonate_the_broker() {
    let broker_identity = Identity::generate();
    let broker_pin = broker_identity.public_bytes();
    let broker = start_tls_broker(broker_identity).await;
    let peer = Identity::generate();

    // Variant 1: the rogue only terminates TLS with its own identity.
    let rogue = start_rogue(Identity::generate(), None, None).await;
    let error = client(&peer, BrokerTrust::pinned(vec![broker_pin]))
        .register(&broker_url(rogue.address, Some(&broker_pin)))
        .await
        .expect_err("the client's pin names the broker, not the rogue");
    assert!(
        matches!(error, RendezvousError::PinMismatch),
        "a rogue certificate is a typed pin mismatch: {error}"
    );
    assert_eq!(
        broker.requests(),
        0,
        "the rogue never forwarded a request to the broker"
    );

    // Variant 2: the rogue terminates TLS and forwards the bytes to the
    // broker. The client's TLS still ends at the rogue, so the pin refuses it -
    // but the forwarding is real, which the control below proves.
    let forwarder = start_rogue(Identity::generate(), Some(broker.address), Some(broker_pin)).await;
    let trusting = client(&peer, BrokerTrust::pinned(vec![forwarder.pin]));
    trusting
        .register(&broker_url(forwarder.address, Some(&forwarder.pin)))
        .await
        .expect("a client that trusts the rogue reaches the broker through it");
    assert_eq!(
        broker.requests(),
        1,
        "the forwarding path is real: it delivered the control's request"
    );
    assert_eq!(forwarder.forwarded(), 1, "the rogue forwarded the control");

    broker.reset();
    let error = client(&peer, BrokerTrust::pinned(vec![broker_pin]))
        .register(&broker_url(forwarder.address, Some(&broker_pin)))
        .await
        .expect_err("forwarding does not help: the client's TLS ends at the rogue");
    assert!(
        matches!(error, RendezvousError::PinMismatch),
        "the pin mismatch is a typed pin mismatch even with a forwarding rogue: {error}"
    );
    assert_eq!(
        broker.requests(),
        0,
        "the pinned client's request never reached the broker"
    );

    rogue.stop().await;
    forwarder.stop().await;
}

#[tokio::test]
async fn a_wrong_pin_is_refused() {
    let broker_identity = Identity::generate();
    let broker_pin = broker_identity.public_bytes();
    let broker = start_tls_broker(broker_identity).await;
    let peer = Identity::generate();

    // Control: the broker answers the client that pins the key it presents.
    client(&peer, BrokerTrust::pinned(vec![broker_pin]))
        .register(&broker_url(broker.address, Some(&broker_pin)))
        .await
        .expect("the broker answers the right pin");
    assert_eq!(broker.requests(), 1);
    broker.reset();

    let wrong = Identity::generate().public_bytes();
    let error = client(&peer, BrokerTrust::pinned(vec![wrong]))
        .register(&broker_url(broker.address, Some(&wrong)))
        .await
        .expect_err("a pin that names no key in the chain fails the handshake");
    assert!(
        matches!(error, RendezvousError::PinMismatch),
        "a wrong pin is a typed pin mismatch: {error}"
    );
    assert_eq!(
        broker.requests(),
        0,
        "the refused handshake never reached HTTP"
    );
}

#[tokio::test]
async fn a_two_pin_trust_survives_a_rotation() {
    let current = Identity::generate();
    let next = Identity::generate();
    let (current_pin, next_pin) = (current.public_bytes(), next.public_bytes());
    let broker_a = start_tls_broker(current).await;
    let peer = Identity::generate();
    let rotation = client(&peer, BrokerTrust::pinned(vec![current_pin, next_pin]));

    rotation
        .register(&broker_url(broker_a.address, None))
        .await
        .expect("the rotation trust reaches the current identity");
    assert_eq!(broker_a.requests(), 1);

    // A fresh port is how the witness expresses "the broker identity changed":
    // the port is not part of the pin.
    let broker_b = start_tls_broker(next).await;
    assert_ne!(broker_a.address, broker_b.address);
    rotation
        .register(&broker_url(broker_b.address, None))
        .await
        .expect("the same trust reaches the rotated identity");
    assert_eq!(broker_b.requests(), 1);

    let old_only = client(&peer, BrokerTrust::pinned(vec![current_pin]));
    let error = old_only
        .register(&broker_url(broker_b.address, None))
        .await
        .expect_err("the old pin alone refuses the new identity");
    assert!(
        matches!(error, RendezvousError::PinMismatch),
        "a pin outside the presented chain is a typed pin mismatch: {error}"
    );
    assert_eq!(
        broker_b.requests(),
        1,
        "the refused handshake never reached the broker"
    );
}

#[tokio::test]
async fn restarting_with_the_same_identity_keeps_the_pin() {
    let path = std::env::temp_dir().join(format!(
        "summrise-witness-identity-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_nanos()
    ));
    let minted =
        summrise_mesh::broker_tls::mint_identity(&path).expect("a fresh identity is minted");
    let pin = minted.public_bytes();
    let peer = Identity::generate();
    let pinned = client(&peer, BrokerTrust::pinned(vec![pin]));

    // The first broker process loads the identity file.
    let first = start_tls_broker(
        summrise_mesh::broker_tls::load_identity(&path).expect("the identity loads"),
    )
    .await;
    pinned
        .register(&broker_url(first.address, Some(&pin)))
        .await
        .expect("the minted pin is the pin the broker presents");
    assert_eq!(first.requests(), 1);

    // Bind the fresh port while the first broker still holds its own, so the
    // restart is provably on a different port, then stop the first one.
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback listener");
    let fresh_address = listener.local_addr().expect("the bound address");
    assert_ne!(fresh_address, first.address);
    first.stop().await;

    // A second broker loads the same file: a new certificate, the same pin.
    let second = serve_tls_broker(
        listener,
        summrise_mesh::broker_tls::load_identity(&path).expect("the identity loads again"),
    )
    .await;
    pinned
        .register(&broker_url(second.address, Some(&pin)))
        .await
        .expect("the pin survives a restart: the certificate is an envelope, not the pin");
    assert_eq!(second.requests(), 1);
    assert_eq!(
        summrise_mesh::broker_tls::pin(
            &summrise_mesh::broker_tls::load_identity(&path).expect("the identity still loads")
        ),
        hex_encode(&pin),
        "the identity file, not the certificate, is the pin"
    );

    std::fs::remove_file(&path).expect("the temporary identity is removed");
}

#[tokio::test]
async fn the_plaintext_loopback_rollback_still_works() {
    let address = start_plaintext_broker().await;
    let broker = format!("http://{address}");
    let peer = Identity::generate();
    let trust = BrokerTrust::default();

    client(&peer, trust.clone())
        .register(&broker)
        .await
        .expect("the rollback path still registers");
    let candidates =
        summrise_mesh::lookup_candidates(&broker, &peer.public_hex(), 0, TIMEOUT, &trust)
            .await
            .expect("the rollback path still looks up");
    assert_eq!(candidates, vec![candidate()]);
}

#[tokio::test]
async fn a_public_plaintext_broker_url_is_refused_by_default() {
    let peer = Identity::generate().public_hex();
    let error = summrise_mesh::lookup_candidates(
        "http://192.0.2.1:80",
        &peer,
        0,
        Duration::from_millis(200),
        &BrokerTrust::default(),
    )
    .await
    .expect_err("a public plaintext broker is refused before connecting");
    assert!(
        matches!(error, RendezvousError::BadUrl(_)),
        "the refusal is the URL policy, not a connection error: {error}"
    );

    // The explicit operator opt-in lets the connection be attempted; there is
    // no server on the documentation address, so an IO error or the timeout is
    // the expected outcome.
    let allowed = BrokerTrust::default().with_insecure_plaintext(true);
    let error = summrise_mesh::lookup_candidates(
        "http://192.0.2.1:80",
        &peer,
        0,
        Duration::from_millis(200),
        &allowed,
    )
    .await
    .expect_err("no server answers on the documentation address");
    assert!(
        matches!(error, RendezvousError::Io(_) | RendezvousError::Timeout),
        "with the opt-in the policy lets it try to connect: {error}"
    );
}

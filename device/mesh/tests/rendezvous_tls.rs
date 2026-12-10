//! The rendezvous client over TLS: a pinned broker answers, and a wrong or
//! missing pin never reaches HTTP.
//!
//! The broker here is the real one (`Broker::serve_tls`), so the handshake, the
//! certificate and the pin check are the production ones. What the tests add is
//! the client's side of the trust decision.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use summrise_mesh::{
    Broker, BrokerTrust, Candidate, CandidateKind, Identity, PublicKey, Rendezvous, RendezvousError,
};

const TIMEOUT: Duration = Duration::from_secs(5);

fn candidate() -> Candidate {
    Candidate::new(CandidateKind::Udp, "10.0.0.1:5000", 900)
}

fn client(identity: &Identity, trust: BrokerTrust) -> Rendezvous {
    Rendezvous::new(identity.clone(), vec![candidate()], 30_000)
        .with_timeout(TIMEOUT)
        .with_broker_trust(trust)
}

/// Start the broker's TLS listener on an ephemeral loopback port.
///
/// Returns the socket address and the pin a client must trust.
async fn start_tls_broker() -> (SocketAddr, PublicKey) {
    let identity = Identity::generate();
    let pin = identity.public_bytes();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    tokio::spawn(async move {
        Broker::new()
            .serve_tls(listener, identity)
            .await
            .expect("the test broker serves")
    });
    (address, pin)
}

/// The https broker URL with the pin the endpoint grammar requires.
fn url(address: SocketAddr, pin: &PublicKey) -> String {
    format!(
        "https://{address}#pin={}",
        summrise_mesh::keys::hex_encode(pin)
    )
}

#[tokio::test]
async fn an_https_broker_answers_register_lookup_request_and_poll() {
    let (address, pin) = start_tls_broker().await;
    let broker = url(address, &pin);
    let requester_identity = Identity::generate();
    let requester = client(&requester_identity, BrokerTrust::pinned(vec![pin]));

    requester
        .register(&broker)
        .await
        .expect("the broker accepts a registration over TLS");
    assert_eq!(
        requester
            .lookup(&broker, &requester_identity.public_hex())
            .await
            .expect("the registration is fresh"),
        vec![candidate()]
    );

    let target_identity = Identity::generate();
    let target = client(&target_identity, BrokerTrust::pinned(vec![pin]));
    target
        .register(&broker)
        .await
        .expect("the target registers over TLS");
    let request = requester
        .request(&broker, &target_identity.public_hex(), "relay-session", 500)
        .await
        .expect("the broker accepts the connect request over TLS");
    assert_eq!(
        target
            .requests(&broker, &target_identity.public_hex())
            .await
            .expect("the inbox answers over TLS"),
        vec![request]
    );
}

#[tokio::test]
async fn a_wrong_pin_is_a_typed_pin_mismatch() {
    let (address, pin) = start_tls_broker().await;
    let peer = Identity::generate();
    let wrong = Identity::generate().public_bytes();
    let wrong_broker = url(address, &wrong);

    let error = client(&peer, BrokerTrust::pinned(vec![wrong]))
        .register(&wrong_broker)
        .await
        .expect_err("a certificate that does not carry the pinned key fails the handshake");
    assert_eq!(
        error,
        RendezvousError::PinMismatch,
        "a pin mismatch has its own typed name, not a generic TLS string"
    );

    // No HTTP request reached the broker: a client that trusts the real pin
    // still sees the peer as unregistered.
    let reader = client(&Identity::generate(), BrokerTrust::pinned(vec![pin]));
    assert_eq!(
        reader.lookup(&url(address, &pin), &peer.public_hex()).await,
        Err(RendezvousError::UnknownPeer(peer.public_hex())),
        "the refused registration never reached the broker"
    );
}

#[tokio::test]
async fn a_handshake_failure_without_a_pinned_certificate_is_not_a_pin_mismatch() {
    // A plaintext server answers the TLS client with bytes that are not TLS:
    // the handshake fails, but no certificate was seen, so the error must stay
    // the generic TLS one instead of claiming a pin mismatch.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    tokio::spawn(async move {
        Broker::new()
            .serve(listener)
            .await
            .expect("the test broker serves")
    });
    let pin = Identity::generate().public_bytes();
    let broker = url(address, &pin);

    let error = client(&Identity::generate(), BrokerTrust::pinned(vec![pin]))
        .register(&broker)
        .await
        .expect_err("a plaintext server completes no TLS handshake");
    assert!(
        matches!(error, RendezvousError::Tls(_)),
        "only a presented certificate with the wrong key is a PinMismatch: {error}"
    );
}

#[tokio::test]
async fn a_missing_pin_is_refused_before_connecting() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    let accepted = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&accepted);
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            counter.fetch_add(1, Ordering::SeqCst);
            drop(stream);
        }
    });

    let error = client(&Identity::generate(), BrokerTrust::default())
        .register(&format!("https://{address}"))
        .await
        .expect_err("https without a pin is refused");
    assert!(
        matches!(error, RendezvousError::BadUrl(_)),
        "https without a pin is a URL refusal: {error}"
    );

    // Give a connection the time it would need to arrive, then count.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        accepted.load(Ordering::SeqCst),
        0,
        "the URL policy refuses before any socket is opened"
    );
}

#[tokio::test]
async fn a_two_pin_trust_accepts_the_broker() {
    let (address, pin) = start_tls_broker().await;
    let broker = url(address, &pin);
    let next = Identity::generate().public_bytes();
    let peer = Identity::generate();

    let trusted = client(&peer, BrokerTrust::pinned(vec![next, pin]));
    trusted
        .register(&broker)
        .await
        .expect("either pin in the set is accepted");
    trusted
        .lookup(&broker, &peer.public_hex())
        .await
        .expect("the broker answers");

    // Neither pin matching is still a refusal.
    let stranger = client(&peer, BrokerTrust::pinned(vec![next]));
    assert!(
        stranger.register(&broker).await.is_err(),
        "a trust that carries neither the broker's key nor the URL's pin is refused"
    );
}

#[tokio::test]
async fn plaintext_loopback_still_works() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    tokio::spawn(async move {
        Broker::new()
            .serve(listener)
            .await
            .expect("the test broker serves")
    });
    let broker = format!("http://{address}");
    let peer = Identity::generate();

    let trusted = client(&peer, BrokerTrust::default());
    trusted
        .register(&broker)
        .await
        .expect("plaintext loopback registers");
    assert_eq!(
        trusted
            .lookup(&broker, &peer.public_hex())
            .await
            .expect("lookup answers"),
        vec![candidate()]
    );
}

use super::*;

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

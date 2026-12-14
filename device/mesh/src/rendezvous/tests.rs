use std::net::{IpAddr, SocketAddr};

use super::*;

fn registration_with_candidates() -> Registration {
    Registration {
        peer_id: "a1b2c3".to_owned(),
        candidates: vec![
            Candidate {
                kind: CandidateKind::Udp,
                addr: "10.0.0.1:5000".to_owned(),
                seen_at_ms: 900,
            },
            Candidate {
                kind: CandidateKind::Tcp,
                addr: "10.0.0.1:5001".to_owned(),
                seen_at_ms: 901,
            },
        ],
        issued_at_ms: 1000,
        ttl_ms: 30_000,
        sig: Vec::new(),
    }
}

#[test]
fn the_signed_message_is_exactly_the_documented_bytes() {
    assert_eq!(
        registration_with_candidates().signed_message(),
        b"a1b2c3\n1000\n30000\nudp:10.0.0.1:5000,tcp:10.0.0.1:5001".to_vec()
    );
}

#[test]
fn the_signed_message_keeps_the_candidate_order() {
    let mut registration = registration_with_candidates();
    registration.candidates.swap(0, 1);

    assert_eq!(
        registration.signed_message(),
        b"a1b2c3\n1000\n30000\ntcp:10.0.0.1:5001,udp:10.0.0.1:5000".to_vec(),
        "the order is part of the signed value"
    );
}

#[test]
fn a_registration_verifies_for_the_key_its_peer_id_names() {
    let identity = Identity::generate();
    let registration = Registration::sign(
        &identity,
        registration_with_candidates().candidates,
        1000,
        30_000,
    );

    assert_eq!(registration.peer_id, identity.public_hex());
    registration
        .verify(&identity.public_bytes())
        .expect("the signer's own pin verifies the registration");
    registration
        .verify_self()
        .expect("the peer id names the signing key");
}

#[test]
fn a_changed_candidate_breaks_the_signature() {
    let identity = Identity::generate();
    let mut registration = Registration::sign(
        &identity,
        registration_with_candidates().candidates,
        1000,
        30_000,
    );
    registration.candidates[0].addr = "10.0.0.9:5000".to_owned();

    assert_eq!(
        registration.verify_self(),
        Err(RendezvousError::BadSignature)
    );
}

#[test]
fn a_changed_kind_breaks_the_signature() {
    let identity = Identity::generate();
    let mut registration = Registration::sign(
        &identity,
        registration_with_candidates().candidates,
        1000,
        30_000,
    );
    registration.candidates[0].kind = CandidateKind::Tcp;

    assert_eq!(
        registration.verify_self(),
        Err(RendezvousError::BadSignature)
    );
}

#[test]
fn a_changed_ttl_breaks_the_signature() {
    let identity = Identity::generate();
    let mut registration = Registration::sign(
        &identity,
        registration_with_candidates().candidates,
        1000,
        30_000,
    );
    registration.ttl_ms = 60_000;

    assert_eq!(
        registration.verify_self(),
        Err(RendezvousError::BadSignature)
    );
}

#[test]
fn a_changed_issued_at_breaks_the_signature() {
    let identity = Identity::generate();
    let mut registration = Registration::sign(
        &identity,
        registration_with_candidates().candidates,
        1000,
        30_000,
    );
    registration.issued_at_ms = 2000;

    assert_eq!(
        registration.verify_self(),
        Err(RendezvousError::BadSignature)
    );
}

#[test]
fn a_registration_signed_by_another_key_is_refused() {
    let victim = Identity::generate();
    let attacker = Identity::generate();
    let mut registration = Registration::sign(
        &attacker,
        registration_with_candidates().candidates,
        1000,
        30_000,
    );
    registration.peer_id = victim.public_hex();

    assert_eq!(
        registration.verify_self(),
        Err(RendezvousError::BadSignature)
    );
}

#[test]
fn a_signature_of_the_wrong_length_is_malformed() {
    let identity = Identity::generate();
    let mut registration = Registration::sign(
        &identity,
        registration_with_candidates().candidates,
        1000,
        30_000,
    );
    registration.sig.truncate(SIGNATURE_BYTES - 1);

    assert!(matches!(
        registration.verify_self(),
        Err(RendezvousError::Malformed(_))
    ));
}

#[test]
fn a_peer_id_that_is_not_a_public_key_is_malformed() {
    let identity = Identity::generate();
    let mut registration = Registration::sign(
        &identity,
        registration_with_candidates().candidates,
        1000,
        30_000,
    );
    registration.peer_id = "not-a-key".to_owned();

    assert!(matches!(
        registration.verify_self(),
        Err(RendezvousError::Malformed(_))
    ));
}

#[test]
fn freshness_is_a_function_of_now_and_the_ttl() {
    let registration = registration_with_candidates();

    assert!(
        !registration.is_stale(1000),
        "a fresh registration is fresh"
    );
    assert!(
        !registration.is_stale(31_000),
        "exactly at the ttl is not older"
    );
    assert!(
        registration.is_stale(31_001),
        "one millisecond past is older"
    );
    assert!(
        !registration.is_stale(0),
        "a clock that runs backwards cannot expire a registration"
    );
}

#[test]
fn a_candidate_is_wire_shaped_as_lowercase_kind_addr_and_stamp() {
    let candidate = Candidate {
        kind: CandidateKind::Tcp,
        addr: "10.0.0.1:5001".to_owned(),
        seen_at_ms: 7,
    };

    assert_eq!(
        serde_json::to_value(&candidate).expect("a candidate is JSON"),
        serde_json::json!({
            "kind": "tcp",
            "addr": "10.0.0.1:5001",
            "seen_at_ms": 7
        })
    );
}

#[test]
fn a_registration_round_trips_through_json() {
    let identity = Identity::generate();
    let registration = Registration::sign(
        &identity,
        registration_with_candidates().candidates,
        1000,
        30_000,
    );
    let json = serde_json::to_vec(&registration).expect("a registration is JSON");
    let parsed: Registration = serde_json::from_slice(&json).expect("the registration parses back");

    assert_eq!(parsed, registration);
    parsed
        .verify_self()
        .expect("the parsed registration still verifies");
}

/// **THE ADDRESS BOOK CARRIES ADDRESSES AND NOTHING ELSE.** A registration is a peer id, its
/// candidates and their stamps. A service name or a workspace fact belongs to the console
/// directory; if one ever appeared here the rendezvous would be a second directory, and every
/// broker would learn what a peer offers and whose it is.
#[test]
fn the_registration_shape_carries_no_service_or_workspace_fact() {
    let registration = registration_with_candidates();
    let signed = String::from_utf8(registration.signed_message())
        .expect("the signed message is the ASCII the format builds");

    let value = serde_json::to_value(&registration).expect("a registration is JSON");
    let mut keys = value
        .as_object()
        .expect("a registration is a JSON object")
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["candidates", "issued_at_ms", "peer_id", "sig", "ttl_ms"],
        "the registration's wire shape is exactly the address facts"
    );

    // The type says the same thing: a sixth fact would not compile here.
    let Registration {
        peer_id: _,
        candidates: _,
        issued_at_ms: _,
        ttl_ms: _,
        sig: _,
    } = registration.clone();

    for absent in ["mcp://", "panel://", "workspace", "service"] {
        assert!(
            !signed.contains(absent),
            "the signed message must not carry {absent:?}: {signed:?}"
        );
    }
}

#[test]
fn a_connect_request_signed_message_is_exactly_the_documented_bytes() {
    let request = ConnectRequest {
        requester_id: "a1b2c3".to_owned(),
        target_id: "d4e5f6".to_owned(),
        session_id: "relay-session".to_owned(),
        issued_at_ms: 1000,
        ttl_ms: 500,
        sig: Vec::new(),
    };

    assert_eq!(
        request.signed_message(),
        b"request\na1b2c3\nd4e5f6\nrelay-session\n1000".to_vec()
    );
}

#[test]
fn a_connect_request_verifies_for_the_key_its_requester_id_names() {
    let identity = Identity::generate();
    let request = ConnectRequest::sign(&identity, "d4e5f6", "relay-session", 1000, 500);

    assert_eq!(request.requester_id, identity.public_hex());
    request
        .verify(&identity.public_bytes())
        .expect("the signer's own pin verifies the request");
    request
        .verify_self()
        .expect("the requester id names the signing key");
}

#[test]
fn a_changed_request_target_session_or_instant_breaks_the_signature() {
    let identity = Identity::generate();
    let request = ConnectRequest::sign(&identity, "d4e5f6", "relay-session", 1000, 500);

    let mut moved = request.clone();
    moved.target_id = "d4e5f7".to_owned();
    assert_eq!(moved.verify_self(), Err(RendezvousError::BadSignature));

    let mut renamed = request.clone();
    renamed.session_id = "another-session".to_owned();
    assert_eq!(renamed.verify_self(), Err(RendezvousError::BadSignature));

    let mut restamped = request;
    restamped.issued_at_ms = 2000;
    assert_eq!(restamped.verify_self(), Err(RendezvousError::BadSignature));
}

#[test]
fn a_connect_request_signed_by_another_key_is_refused() {
    let victim = Identity::generate();
    let attacker = Identity::generate();
    let mut request =
        ConnectRequest::sign(&attacker, victim.public_hex(), "relay-session", 1000, 500);
    request.requester_id = victim.public_hex();

    assert_eq!(request.verify_self(), Err(RendezvousError::BadSignature));
}

#[test]
fn connect_request_freshness_is_a_function_of_now_and_the_ttl() {
    let identity = Identity::generate();
    let request = ConnectRequest::sign(&identity, "d4e5f6", "relay-session", 1000, 500);

    assert!(!request.is_expired(1000), "a fresh request is fresh");
    assert!(!request.is_expired(1500), "exactly at the ttl is not older");
    assert!(request.is_expired(1501), "one millisecond past is older");
    assert!(
        !request.is_expired(0),
        "a clock that runs backwards cannot expire a request"
    );
}

#[test]
fn a_connect_request_round_trips_through_json() {
    let identity = Identity::generate();
    let request = ConnectRequest::sign(&identity, "d4e5f6", "relay-session", 1000, 500);
    let json = serde_json::to_vec(&request).expect("a request is JSON");
    let parsed: ConnectRequest = serde_json::from_slice(&json).expect("the request parses back");

    assert_eq!(parsed, request);
    parsed
        .verify_self()
        .expect("the parsed request still verifies");
}

async fn spawn_broker() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback listener is bindable");
    let address = listener.local_addr().expect("the bound address is known");
    tokio::spawn(async move {
        axum::serve(listener, crate::broker::Broker::new().router())
            .await
            .expect("the test broker serves");
    });
    format!("http://{address}")
}

fn client(identity: &Identity, candidates: Vec<Candidate>, now_ms: u64, ttl_ms: u64) -> Rendezvous {
    Rendezvous::with_clock(identity.clone(), candidates, ttl_ms, move || now_ms)
}

fn broker_pin(identity: &Identity) -> PublicKey {
    identity.public_bytes()
}

#[test]
fn an_endpoint_is_parsed_with_its_scheme_port_and_bare_host() {
    let parsed = BrokerEndpoint::parse("http://127.0.0.1:8080/").expect("a loopback origin");
    assert_eq!(parsed.authority(), "127.0.0.1:8080");
    assert_eq!(host_of(&parsed.authority()), "127.0.0.1");

    let parsed = BrokerEndpoint::parse("http://[::1]:8080").expect("an IPv6 origin");
    assert_eq!(parsed.authority(), "[::1]:8080");
    assert_eq!(
        host_of(&parsed.authority()),
        "::1",
        "the host is bare for ServerName"
    );

    let parsed = BrokerEndpoint::parse("http://[::1]").expect("an IPv6 origin");
    assert_eq!(host_of(&parsed.authority()), "::1");
}

#[test]
fn a_plaintext_broker_is_dialable_only_on_the_local_boundary() {
    for url in [
        "http://127.0.0.1:8080",
        "http://localhost:8080",
        "http://[::1]:8080",
        "http://10.1.2.3:8080",
        "http://192.168.1.2:8080",
        "http://100.64.0.1:8080",
        "http://169.254.1.1:8080",
        "http://[fd00::1]:8080",
    ] {
        BrokerEndpoint::parse(url).unwrap_or_else(|error| panic!("{url} is local: {error}"));
    }

    let error = BrokerEndpoint::parse("http://203.0.113.9:8080")
        .expect_err("a public plaintext broker is refused by default");
    assert!(error.to_string().contains("203.0.113.9"), "{error}");

    // A DNS name is not local: only `localhost` is local by name.
    assert!(BrokerEndpoint::parse("http://broker.example:80").is_err());

    // The explicit opt-in is the only way to allow it.
    BrokerEndpoint::parse_with("http://203.0.113.9:8080", true)
        .expect("the operator's explicit opt-in allows public plaintext");
    let brokers = parse_broker_list_with("http://203.0.113.9:8080", true)
        .expect("the list applies the same opt-in");
    assert_eq!(brokers.len(), 1);
}

#[test]
fn an_https_broker_needs_a_pin_and_a_plaintext_broker_refuses_one() {
    let error = BrokerEndpoint::parse("https://127.0.0.1:8443")
        .expect_err("an https broker without a pin has no identity to check");
    assert!(error.to_string().contains("pin"), "{error}");

    let pin = broker_pin(&Identity::generate());
    let error = BrokerEndpoint::parse(&format!(
        "http://127.0.0.1:8080#pin={}",
        keys::hex_encode(&pin)
    ))
    .expect_err("a pin with a plaintext broker would never be used");
    assert!(error.to_string().contains("pin"), "{error}");

    BrokerEndpoint::parse(&format!(
        "https://127.0.0.1:8443#pin={}",
        keys::hex_encode(&pin)
    ))
    .expect("https with a pin is a complete endpoint");
}

#[test]
fn a_pin_set_verifier_accepts_every_pin_in_the_set_and_nothing_else() {
    use rustls::client::danger::ServerCertVerifier;

    let broker = Identity::generate();
    let other = Identity::generate();
    let certificate = crate::cert::self_signed(&broker).expect("a certificate");
    let name = rustls::pki_types::ServerName::try_from("broker.example").expect("a name");
    let now = rustls::pki_types::UnixTime::since_unix_epoch(Duration::from_secs(0));

    assert_eq!(
        crate::endpoint::PinnedServerVerifier::with_pins(Vec::new()).unwrap_err(),
        crate::endpoint::EndpointError::MissingPin,
        "an empty pin set is never an accept-all verifier"
    );

    for pins in [
        vec![broker_pin(&broker)],
        vec![broker_pin(&other), broker_pin(&broker)],
        vec![broker_pin(&broker), broker_pin(&other)],
    ] {
        let verifier =
            crate::endpoint::PinnedServerVerifier::with_pins(pins).expect("a non-empty set");
        verifier
            .verify_server_cert(&certificate, &[], &name, &[], now)
            .expect("the broker's key is in the set");
    }

    let verifier = crate::endpoint::PinnedServerVerifier::with_pins(vec![broker_pin(&other)])
        .expect("a non-empty set");
    assert!(
        verifier
            .verify_server_cert(&certificate, &[], &name, &[], now)
            .is_err(),
        "a set that does not carry the broker's key is refused"
    );
}

#[test]
fn a_trust_is_built_from_the_hex_pins_a_config_carries() {
    let primary = Identity::generate();
    let next = Identity::generate();
    let trust = BrokerTrust::from_hex(Some(&primary.public_hex()), Some(&next.public_hex()), false)
        .expect("two valid pins");
    assert_eq!(
        trust.pins().to_vec(),
        vec![broker_pin(&primary), broker_pin(&next)]
    );
    assert!(!trust.allows_insecure_plaintext());

    assert_eq!(
        BrokerTrust::from_hex(None, None, true).expect("no pins"),
        BrokerTrust::default().with_insecure_plaintext(true)
    );

    assert!(
        BrokerTrust::from_hex(None, Some(&next.public_hex()), false).is_err(),
        "a rotation pin without a primary is refused"
    );
    assert!(
        BrokerTrust::from_hex(
            Some(&primary.public_hex()),
            Some(&primary.public_hex()),
            false
        )
        .is_err(),
        "a duplicate pin is refused"
    );
    assert!(
        BrokerTrust::from_hex(Some("not-a-pin"), None, false).is_err(),
        "a malformed pin is refused"
    );
}

#[test]
fn the_client_signs_with_its_own_identity() {
    let identity = Identity::generate();
    let registration = Rendezvous::new(identity.clone(), Vec::new(), 30_000).registration();

    assert_eq!(registration.peer_id, identity.public_hex());
    registration
        .verify_self()
        .expect("the client's own registration names its key");
}

#[tokio::test]
async fn a_lookup_answers_addresses_by_peer_id() {
    let broker = spawn_broker().await;
    let identity = Identity::generate();
    let candidates = vec![
        Candidate::new(CandidateKind::Udp, "10.0.0.1:5000", 900),
        Candidate::new(CandidateKind::Tcp, "10.0.0.1:5001", 901),
    ];
    let client = client(&identity, candidates.clone(), 1_000, 30_000);

    client
        .register(&broker)
        .await
        .expect("the broker accepts a signed registration");
    let answer = client
        .lookup(&broker, &identity.public_hex())
        .await
        .expect("the registration is fresh");

    assert_eq!(answer, candidates);

    // The wire answer is the candidates and their stamp: no name, no owner, no service.
    let (status, body) = request(
        &broker,
        &BrokerTrust::default(),
        "GET",
        &format!("/lookup/{}?now_ms=1000", identity.public_hex()),
        None,
        Duration::from_secs(2),
    )
    .await
    .expect("the broker answers a lookup");
    assert_eq!(status, 200);
    let answer: serde_json::Value =
        serde_json::from_slice(&body).expect("the lookup answer is JSON");
    let answer = answer
        .as_object()
        .expect("the lookup answer is a JSON object");
    let mut keys = answer.keys().map(String::as_str).collect::<Vec<_>>();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["candidates", "issued_at_ms"],
        "the lookup answer is addresses and their stamp only"
    );
    for absent in ["peer_id", "owner", "name", "names", "services", "workspace"] {
        assert!(
            !answer.contains_key(absent),
            "the lookup answer must not carry {absent:?}"
        );
    }
    let mut candidate_keys = answer["candidates"][0]
        .as_object()
        .expect("a candidate is a JSON object")
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>();
    candidate_keys.sort_unstable();
    assert_eq!(
        candidate_keys,
        ["addr", "kind", "seen_at_ms"],
        "a candidate is an address fact only"
    );
}

/// **THE BROKER'S CLOCK IS THE ONE THAT AGES A REGISTRATION.** This test used to assert the
/// opposite — that the client's `now_ms` is the clock the broker saw — which was the defect: a client
/// an hour ahead deleted every other peer's registration. A far-ahead client now sees exactly what a
/// correct one does, because the broker does not read the number it sends.
#[test]
fn a_broker_url_is_validated_without_contacting_it() {
    assert_eq!(
        validate_broker_url("http://127.0.0.1:8080/").expect("a plain origin"),
        "127.0.0.1:8080"
    );
    for bad in [
        "http://host:1/path",
        "broker.example:1",
        "http://host:1?x=1",
        // `https` is a shape the grammar knows, but without a pin it has no identity.
        "https://broker.example",
    ] {
        assert!(
            matches!(validate_broker_url(bad), Err(RendezvousError::BadUrl(_))),
            "{bad:?} must be refused at startup, not at the first lookup"
        );
    }
    let pin = keys::hex_encode(&broker_pin(&Identity::generate()));
    assert_eq!(
        validate_broker_url(&format!("https://broker.example#pin={pin}"))
            .expect("https with a pin"),
        "broker.example"
    );
}

#[tokio::test]
async fn a_lookup_needs_no_identity() {
    let broker = spawn_broker().await;
    let identity = Identity::generate();
    let peer_id = identity.public_hex();
    let registrar = client(&identity, Vec::new(), 1_000, 30_000);
    registrar
        .register(&broker)
        .await
        .expect("the peer registers");

    // The free function answers with the candidates and signs nothing.
    let candidates = lookup_candidates(
        &broker,
        &peer_id,
        1_000,
        Duration::from_secs(2),
        &BrokerTrust::default(),
    )
    .await
    .expect("a registered peer is found");
    assert!(candidates.is_empty(), "no candidates were published");

    let unknown = Identity::generate().public_hex();
    assert_eq!(
        lookup_candidates(
            &broker,
            &unknown,
            1_000,
            Duration::from_secs(2),
            &BrokerTrust::default()
        )
        .await,
        Err(RendezvousError::UnknownPeer(unknown))
    );
    assert!(
        matches!(
            lookup_candidates(
                &broker,
                "not-a-key",
                1_000,
                Duration::from_secs(2),
                &BrokerTrust::default()
            )
            .await,
            Err(RendezvousError::Malformed(_))
        ),
        "a malformed peer id is refused before any request leaves"
    );
}

#[tokio::test]
async fn a_lookup_with_a_client_clock_far_ahead_still_sees_the_registration() {
    let broker = spawn_broker().await;
    let identity = Identity::generate();
    let candidates = vec![Candidate::new(CandidateKind::Udp, "10.0.0.1:5000", 900)];
    let early = client(&identity, candidates.clone(), 1_000, 30_000);
    early
        .register(&broker)
        .await
        .expect("the broker accepts a signed registration");
    early
        .lookup(&broker, &identity.public_hex())
        .await
        .expect("the registration is fresh at its issue instant");

    let fast = client(&identity, candidates.clone(), 3_600_000, 30_000);
    assert_eq!(
        fast.lookup(&broker, &identity.public_hex()).await,
        Ok(candidates),
        "freshness is the broker's clock; the caller's cannot age another peer's entry"
    );
}

#[tokio::test]
async fn a_connect_request_is_left_once_and_taken_once() {
    let broker = spawn_broker().await;
    let target_identity = Identity::generate();
    let target_id = target_identity.public_hex();
    let requester_identity = Identity::generate();

    let target = client(&target_identity, Vec::new(), 1_000, 30_000);
    target
        .register(&broker)
        .await
        .expect("the target registers");
    let requester = client(&requester_identity, Vec::new(), 1_000, 30_000);

    let request = requester
        .request(&broker, &target_id, "relay-session", 500)
        .await
        .expect("the broker accepts the connect request");
    assert_eq!(request.target_id, target_id);
    assert_eq!(request.requester_id, requester_identity.public_hex());

    assert_eq!(
        target.requests(&broker, &target_id).await,
        Ok(vec![request.clone()]),
        "the target takes the request it was left"
    );
    assert_eq!(
        target.requests(&broker, &target_id).await,
        Ok(Vec::new()),
        "the inbox is one-shot"
    );
}

/// **THE TTL RUNS FROM RECEIPT, and this is the one test that lets real time pass**, because the
/// boundary under test IS the broker's wall clock: a note's signed stamp cannot be advanced by a
/// caller without also changing that caller's clock, which the broker now ignores.
#[tokio::test]
async fn an_expired_connect_request_is_not_delivered() {
    let broker = spawn_broker().await;
    let target_identity = Identity::generate();
    let target_id = target_identity.public_hex();
    let requester_identity = Identity::generate();

    let target = client(&target_identity, Vec::new(), 1_000, 30_000);
    target
        .register(&broker)
        .await
        .expect("the target registers");
    let requester = client(&requester_identity, Vec::new(), 1_000, 30_000);
    requester
        .request(&broker, &target_id, "relay-session", 1)
        .await
        .expect("the broker accepts the request");
    tokio::time::sleep(std::time::Duration::from_millis(10)).await;

    assert_eq!(
        target.requests(&broker, &target_id).await,
        Ok(Vec::new()),
        "a request past its ttl measured from receipt is dropped, not delivered"
    );
}

#[tokio::test]
async fn a_request_for_an_unknown_target_is_an_unknown_peer_error() {
    let broker = spawn_broker().await;
    let requester = client(&Identity::generate(), Vec::new(), 1_000, 30_000);
    let stranger = Identity::generate().public_hex();

    assert_eq!(
        requester
            .request(&broker, &stranger, "relay-session", 500)
            .await,
        Err(RendezvousError::UnknownPeer(stranger))
    );
}

#[tokio::test]
async fn an_unknown_peer_is_an_unknown_peer_error() {
    let broker = spawn_broker().await;
    let identity = Identity::generate();
    let stranger = Identity::generate();
    let client = client(&identity, Vec::new(), 1_000, 30_000);

    assert_eq!(
        client.lookup(&broker, &stranger.public_hex()).await,
        Err(RendezvousError::UnknownPeer(stranger.public_hex()))
    );
}

#[tokio::test]
async fn a_full_broker_is_a_typed_table_full() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    tokio::spawn(async move {
        axum::serve(listener, crate::broker::Broker::with_capacity(1).router())
            .await
            .expect("the test broker serves");
    });
    let broker = format!("http://{address}");

    let first = client(&Identity::generate(), Vec::new(), 1_000, 30_000);
    first
        .register(&broker)
        .await
        .expect("the first peer fits in the table");
    let second = client(&Identity::generate(), Vec::new(), 1_000, 30_000);
    assert_eq!(
        second.register(&broker).await,
        Err(RendezvousError::TableFull),
        "a 429 is the broker's typed admission refusal, not a generic refusal"
    );
}

#[tokio::test]
async fn an_https_broker_url_without_a_pin_is_refused_without_a_connection() {
    let client = client(&Identity::generate(), Vec::new(), 1_000, 30_000);

    let error = client
        .register("https://127.0.0.1:8443")
        .await
        .expect_err("https without a pin is refused before any socket");
    assert!(matches!(error, RendezvousError::BadUrl(_)), "{error}");
}

#[tokio::test]
async fn a_broker_url_with_a_path_is_refused() {
    let client = client(&Identity::generate(), Vec::new(), 1_000, 30_000);

    let error = client
        .register("http://127.0.0.1:8080/rendezvous")
        .await
        .expect_err("the client's broker URL is an origin, not a base path");
    assert!(matches!(error, RendezvousError::BadUrl(_)), "{error}");
}

// ---- C2-1: broker and relay endpoint sets -------------------------------------------------

/// The one plaintext broker shape a legacy config has: a loopback origin, no pin.
#[test]
fn a_legacy_single_broker_is_the_one_element_set() {
    let endpoint =
        BrokerEndpoint::parse("http://127.0.0.1:8080").expect("a loopback origin is allowed");
    assert_eq!(endpoint.authority(), "127.0.0.1:8080");
    assert_eq!(endpoint.pin, None);

    let set = parse_broker_list("http://127.0.0.1:8080").expect("one endpoint is a set");
    assert_eq!(set, vec![endpoint]);
}

#[test]
fn an_https_broker_without_a_pin_is_refused() {
    let error = BrokerEndpoint::parse("https://127.0.0.1:8443")
        .expect_err("TLS without a pin has no identity to check");
    assert!(matches!(error, RendezvousError::BadUrl(_)), "{error}");
    assert!(error.to_string().contains("pin"), "{error}");
}

#[test]
fn a_plaintext_broker_outside_the_private_boundary_is_refused() {
    for public in [
        "http://8.8.8.8:8080",
        "http://192.0.2.1:8080",
        "http://[2001:db8::1]:8080",
    ] {
        let error = BrokerEndpoint::parse(public).expect_err("plaintext is local or private only");
        assert!(
            matches!(error, RendezvousError::BadUrl(_)),
            "{public}: {error}"
        );
    }
    for local in [
        "http://127.0.0.1:8080",
        "http://10.1.2.3:8080",
        "http://192.168.1.5:8080",
        "http://172.16.0.1:8080",
        "http://169.254.0.1:8080",
        "http://100.100.1.2:8080",
        "http://[::1]:8080",
        "http://[fd7a:115c:a1e0::1]:8080",
        "http://localhost:8080",
    ] {
        BrokerEndpoint::parse(local)
            .unwrap_or_else(|error| panic!("{local} must be inside the boundary: {error}"));
    }
}

#[test]
fn a_pin_on_a_plaintext_broker_is_refused() {
    let pin = "11".repeat(32);
    let error = BrokerEndpoint::parse(&format!("http://127.0.0.1:8080#pin={pin}"))
        .expect_err("a pin authenticates TLS, and plaintext has none");
    assert!(matches!(error, RendezvousError::BadUrl(_)), "{error}");
}

#[test]
fn a_duplicate_broker_origin_is_refused() {
    let error = parse_broker_list("http://127.0.0.1:8080,http://127.0.0.1:8080")
        .expect_err("the same broker twice is a configuration mistake");
    assert!(matches!(error, RendezvousError::BadUrl(_)), "{error}");
}

#[test]
fn a_malformed_pin_is_refused_by_name_not_by_panic() {
    for fragment in [
        "pin=zz",
        "pin=11",
        &format!("pin={}", "AB".repeat(32)),
        "pin=",
    ] {
        let error = BrokerEndpoint::parse(&format!("https://127.0.0.1:8443#{fragment}"))
            .expect_err("a malformed pin is refused");
        assert!(
            matches!(error, RendezvousError::BadUrl(_)),
            "{fragment}: {error}"
        );
        assert!(error.to_string().contains("pin"), "{fragment}: {error}");
    }
}

#[test]
fn a_broker_url_with_a_path_query_or_userinfo_is_refused() {
    for bad in [
        "http://127.0.0.1:8080/rendezvous",
        "http://127.0.0.1:8080?now=1",
        "http://user:pass@127.0.0.1:8080",
    ] {
        let error = BrokerEndpoint::parse(bad).expect_err("an origin has no path, query or user");
        assert!(
            matches!(error, RendezvousError::BadUrl(_)),
            "{bad}: {error}"
        );
    }
}

#[test]
fn more_than_eight_brokers_is_refused() {
    let nine = (1..=9)
        .map(|index| format!("http://127.0.0.{index}:8080"))
        .collect::<Vec<_>>()
        .join(",");
    let error = parse_broker_list(&nine).expect_err("a list has a cap");
    assert!(matches!(error, RendezvousError::BadUrl(_)), "{error}");
}

#[test]
fn a_pin_travels_with_its_endpoint() {
    let pinned = Identity::generate();
    let pin = pinned.public_hex();
    let set = parse_broker_list(&format!(
        "http://127.0.0.1:8080,https://127.0.0.2:8443#pin={pin}"
    ))
    .expect("one plaintext and one pinned endpoint");
    assert_eq!(set.len(), 2);
    assert_eq!(set[0].pin, None);
    assert_eq!(
        set[1].pin,
        Some(pinned.public_bytes()),
        "the pin belongs to the endpoint it was written after"
    );
}

#[test]
fn a_relay_list_is_parsed_in_order() {
    let relays = parse_relay_list("127.0.0.1:9000, 10.0.0.2:9001").expect("two relay addresses");
    assert_eq!(
        relays,
        vec![
            "127.0.0.1:9000".parse::<SocketAddr>().expect("an address"),
            "10.0.0.2:9001".parse::<SocketAddr>().expect("an address"),
        ]
    );
    assert_eq!(
        parse_relay_list("  ").expect("no relay is direct only"),
        Vec::new()
    );
    assert!(parse_relay_list("not-an-address").is_err());
}

/// The B1 boundary rule, moved here so the broker binary and the broker URL
/// validation read one classifier instead of two copies.
#[test]
fn the_boundary_allows_loopback_and_private_addresses() {
    for allowed in [
        "127.0.0.1",
        "::1",
        "10.1.2.3",
        "192.168.1.5",
        "172.16.0.1",
        "169.254.0.1",
        "fe80::1",
        "fd7a:115c:a1e0::1",
        "100.100.1.2",
    ] {
        let ip: IpAddr = allowed.parse().expect("an address");
        assert!(is_local_or_private(ip), "{allowed} is inside the boundary");
    }
    for refused in [
        "0.0.0.0",
        "::",
        "224.0.0.1",
        "ff02::1",
        "192.0.2.1",
        "2001:db8::1",
        "8.8.8.8",
    ] {
        let ip: IpAddr = refused.parse().expect("an address");
        assert!(
            !is_local_or_private(ip),
            "{refused} is outside the boundary"
        );
    }
}

/// The relay suffix travels inside `session_id`, so the requester's
/// signature covers it: moving a request to another relay breaks it.
#[test]
fn a_relay_suffix_is_part_of_the_signed_request() {
    let identity = Identity::generate();
    let target = Identity::generate().public_hex();
    let session = "0123456789abcdef0123456789abcdef@127.0.0.1:9000";
    let request = ConnectRequest::sign(&identity, &target, session, 1000, 500);
    request
        .verify_self()
        .expect("the suffix is signed with the request");

    let mut moved = request;
    moved.session_id = "0123456789abcdef0123456789abcdef@127.0.0.1:9001".to_owned();
    assert_eq!(
        moved.verify_self(),
        Err(RendezvousError::BadSignature),
        "the relay choice is authenticated, not just carried"
    );
}

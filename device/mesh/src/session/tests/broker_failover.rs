use super::*;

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

//! The caller-side dial: pairing, pins, fallback and the relay path.
//!
//! A pure move from `mesh/tests.rs`. The assertions are unchanged; the shared
//! fixtures stay in the parent test module and are reached through [`super`].

use super::*;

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

    let mut dialer = dialer(&dialer_device);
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

/// A `Dialer`'s outbound session is client-only: the device's served registration stays the
/// broker's entry for its peer id, and the serve half still answers afterwards.
///
/// Regression: `Dialer` joined a full mesh session, publishing a second registration under the
/// same peer id and replacing the served endpoint with an unserved UDP port (the same bug class
/// as the hostless dial pool).
#[tokio::test]
async fn a_dialer_dial_leaves_the_served_registration_answering() {
    let broker = start_broker().await;
    let relay = start_relay().await;
    let (dialer_device, target) = ordered(
        device("mesh-dialer-reg-a", &broker, Some(relay)),
        device("mesh-dialer-reg-b", &broker, Some(relay)),
    );
    let _own_serving = start_serving(&dialer_device).await;
    let _target_serving = start_serving(&target).await;
    // A third device dials the first one's serve half after its Dialer has dialed out.
    let peer = device("mesh-dialer-reg-c", &broker, Some(relay));

    let before = Rendezvous::new(
        dialer_device.link.identity.clone(),
        Vec::new(),
        REGISTRATION_TTL_MS,
    )
    .with_timeout(Duration::from_millis(summrise_mesh::LOOKUP_TIMEOUT_MS))
    .lookup(&broker, &dialer_device.peer_id())
    .await
    .expect("the served registration is published");
    assert!(
        !before.is_empty(),
        "the served session registers its candidates: {before:?}"
    );

    let mut outbound = dialer(&dialer_device);
    outbound.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    let route = route_for(&dialer_device.peer_id(), &target.peer_id(), Vec::new());
    let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
    let dialed = timeout(
        PATIENCE,
        outbound.dial(
            &route,
            &signing().verifying_key(),
            state_call(201),
            Some(grant),
            "call-201",
        ),
    )
    .await
    .expect("the dial timed out")
    .expect("the dialer reaches the target");
    assert_eq!(dialed.answer["result"]["id"], 201, "{}", dialed.answer);

    // The outbound session published nothing: the broker still names the served endpoint.
    let after = Rendezvous::new(
        dialer_device.link.identity.clone(),
        Vec::new(),
        REGISTRATION_TTL_MS,
    )
    .with_timeout(Duration::from_millis(summrise_mesh::LOOKUP_TIMEOUT_MS))
    .lookup(&broker, &dialer_device.peer_id())
    .await
    .expect("the served registration is still published");
    assert_eq!(
        after, before,
        "the dialer's outbound session must not replace the served registration"
    );

    // And a peer that asks the broker still reaches the dialer device's serve half.
    let mut reverse = dialer(&peer);
    reverse.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
    let back_route = route_for(&peer.peer_id(), &dialer_device.peer_id(), Vec::new());
    let back_grant = grant_for(&dialer_device.peer_id(), &["state.get"], now_ms() + 60_000);
    let answered = timeout(
        PATIENCE,
        reverse.dial(
            &back_route,
            &signing().verifying_key(),
            state_call(301),
            Some(back_grant),
            "call-301",
        ),
    )
    .await
    .expect("the reverse dial timed out")
    .expect("the serve half answers through the served registration");
    assert_eq!(answered.answer["result"]["id"], 301, "{}", answered.answer);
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

    let mut dialer = dialer(&dialer_device);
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

    let mut dialer = dialer(&dialer_device);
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

    let mut dialer = dialer(&dialer_device);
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

    let mut dialer = dialer(&dialer_device);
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

    let mut dialer = dialer(&dialer_device);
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
    let mut dialer = dialer(&device);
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

    let mut dialer = dialer(&dialer_device);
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

    let mut dialer = dialer(&dialer_device);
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

    let mut dialer = dialer(&dialer_device);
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

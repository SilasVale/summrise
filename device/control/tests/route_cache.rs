//! Route issuance through the candidate cache: one broker lookup per target inside the fresh
//! window, a stale fallback while the broker fails, and a fresh lookup once it recovers.

mod common;

use std::sync::Arc;

use common::*;
use summrise_control::serve::{
    CachedRouteBroker, RouteBrokerError, ROUTE_CANDIDATE_FRESH_MS, ROUTE_CANDIDATE_STALE_MS,
};
use summrise_control::token::{authenticate_token, prepare, DeviceRef, PrepareRefusal};
use summrise_control::tokens::TokenScope;
use summrise_control::workspace::Role;

fn tenant(tag: &str) -> Fixture {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    rt.block_on(Fixture::new(tag, Some("http://127.0.0.1:8080")))
}

fn candidate(addr: &str) -> summrise_mesh::Candidate {
    summrise_mesh::Candidate::new(summrise_mesh::CandidateKind::Udp, addr, NOW)
}

#[test]
fn prepare_reuses_route_candidates_inside_the_fresh_window_and_falls_back_to_stale() {
    let fixture = tenant("route-cache");
    fixture.seed_device(&fixture.device_a, None);
    let (_, secret) = fixture.create_token(
        "fleet",
        TokenScope::Devices(vec![fixture.device_a.clone()]),
        &["files.read"],
        Some(1),
        Some(Role::Operator),
        None,
    );
    let facts = authenticate_token(&fixture.state, &secret, NOW).unwrap();
    let target = DeviceRef {
        wire_id: fixture.device_a.clone(),
        name: None,
        peer_id: fixture.device_a.clone(),
    };
    let state = fixture
        .state
        .clone()
        .with_route_broker(Arc::new(CachedRouteBroker::new(fixture.broker.clone())));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    fixture.broker.answer(vec![candidate("192.0.2.10:41000")]);
    let base = NOW + 5_000;
    let first = rt
        .block_on(prepare(&state, &facts, &target, base))
        .expect("the first prepare looks the candidates up");
    let second = rt
        .block_on(prepare(
            &state,
            &facts,
            &target,
            base + ROUTE_CANDIDATE_FRESH_MS - 1,
        ))
        .expect("the second prepare inside the fresh window succeeds");
    assert_eq!(
        first
            .route
            .as_ref()
            .unwrap()
            .envelope
            .route_grant
            .candidates[0]
            .addr,
        "192.0.2.10:41000"
    );
    assert_eq!(
        second
            .route
            .as_ref()
            .unwrap()
            .envelope
            .route_grant
            .candidates[0]
            .addr,
        "192.0.2.10:41000"
    );
    assert_eq!(
        fixture.broker.calls().len(),
        1,
        "one broker lookup covers both prepares inside the fresh window"
    );

    // The broker fails: a prepare past the fresh window still succeeds from the stale answer.
    fixture.broker.fail(RouteBrokerError::Timeout);
    let stale = rt
        .block_on(prepare(
            &state,
            &facts,
            &target,
            base + ROUTE_CANDIDATE_FRESH_MS + 1,
        ))
        .expect("the stale answer covers a broker timeout");
    assert!(stale.route.is_some());
    assert_eq!(fixture.broker.calls().len(), 2);

    // Past the stale window the failure is reported instead of serving an old answer forever.
    let refused = match rt.block_on(prepare(
        &state,
        &facts,
        &target,
        base + ROUTE_CANDIDATE_STALE_MS + 1,
    )) {
        Ok(_) => panic!("the stale window is bounded"),
        Err(refusal) => refusal,
    };
    assert_eq!(refused, PrepareRefusal::Unavailable);
    assert_eq!(fixture.broker.calls().len(), 3);

    // Once the broker recovers, a fresh lookup picks up the peer's new candidate.
    fixture.broker.answer(vec![candidate("192.0.2.10:42000")]);
    let updated = rt
        .block_on(prepare(
            &state,
            &facts,
            &target,
            base + ROUTE_CANDIDATE_STALE_MS + 2,
        ))
        .expect("the recovered broker is asked again");
    assert_eq!(
        updated
            .route
            .as_ref()
            .unwrap()
            .envelope
            .route_grant
            .candidates[0]
            .addr,
        "192.0.2.10:42000"
    );
    assert_eq!(fixture.broker.calls().len(), 4);
}

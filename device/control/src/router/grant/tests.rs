//! The signed route grant's tests: the issuer names the caller and target, bounds lifetime and
//! candidates, keeps the panel door out, and round-trips the shape the wire reader validates.

use ed25519_dalek::Signature;
use serde_json::json;
use summrise_protocol::route::{
    CandidateKind, RouteCandidate, RouteGrantEnvelope, MAX_ROUTE_TTL_MS,
};
use summrise_protocol::{ResolveRequest, ServiceName, ServiceRef, UriScheme};

use super::route_tests::{device, id, panel, route_revoked, route_v1, scope, v1};
use super::{
    issue_route, issue_route_for, issue_route_for_configured, GrantInput, GrantRefusal,
    IssuedRoute, RouteDecision, TargetGrantInput, PEER_ROUTE_TTL_MS,
};
use crate::hex;

#[test]
fn the_router_issues_no_route_grant_to_a_revoked_target() {
    let a = id(0xa1);
    let devices = [device(&a, Some("alpha"))];
    let allowed = [a.clone()];
    let request = v1("terminal");
    let decision = route_revoked(
        &request,
        &scope(&allowed, &devices),
        std::slice::from_ref(&a),
        &|peer| peer == a,
    );
    let service = ServiceRef::new(
        UriScheme::Mcp,
        ServiceName::parse("terminal").expect("a service name"),
    );
    let key = ed25519_dalek::SigningKey::from_bytes(&[0x51; 32]);
    let input = GrantInput {
        decision: &decision,
        service,
        workspace: &"ab".repeat(16),
        caller: &"cd".repeat(32),
        grant_epoch: 1,
        id: &"ef".repeat(8),
        candidates: &[],
        now_ms: 1_000,
        ttl_ms: 1_000,
    };
    assert_eq!(
        issue_route(input, &key),
        Err(GrantRefusal::NotResolved),
        "a revoked target gets no grant to dial"
    );
}

const WORKSPACE: &str = "0123456789abcdef0123456789abcdef";
const ROUTE_ID: &str = "0123456789abcdef";
const NOW: u64 = 1_700_000_000_000;

fn caller() -> String {
    id(0xb2)
}

fn signing() -> ed25519_dalek::SigningKey {
    ed25519_dalek::SigningKey::from_bytes(&[0x51; 32])
}

fn candidate(addr: &str) -> RouteCandidate {
    RouteCandidate::new(CandidateKind::Udp, addr).expect("a candidate")
}

/// The decision for one device holding `terminal`.
fn resolved(target: &str) -> (RouteDecision, ResolveRequest) {
    let devices = [device(target, Some("alpha"))];
    let allowed = [target.to_owned()];
    let request = v1("terminal");
    let decision = route_v1(
        &request,
        &scope(&allowed, &devices),
        std::slice::from_ref(&target.to_owned()),
        &|_| true,
    );
    (decision, request)
}

fn service(request: &ResolveRequest) -> summrise_protocol::ServiceRef {
    match request {
        ResolveRequest::V1(request) => request.service.clone(),
        ResolveRequest::Legacy(_) => unreachable!("the fixture asks v1"),
    }
}

fn issue(
    decision: &RouteDecision,
    service: summrise_protocol::ServiceRef,
    candidates: &[RouteCandidate],
    ttl_ms: u64,
) -> Result<RouteGrantEnvelope, GrantRefusal> {
    issue_route(
        GrantInput {
            decision,
            service,
            workspace: WORKSPACE,
            caller: &caller(),
            grant_epoch: 7,
            id: ROUTE_ID,
            candidates,
            now_ms: NOW,
            ttl_ms,
        },
        &signing(),
    )
}

#[test]
fn a_resolved_route_issues_a_signed_grant_naming_the_caller_and_target() {
    let target = id(0xa1);
    let (decision, request) = resolved(&target);
    let candidates = [candidate("10.0.0.2:51820"), candidate("10.0.0.3:51820")];

    let grant = issue(&decision, service(&request), &candidates, 60_000)
        .expect("a resolved route issues a grant");

    assert_eq!(grant.route_grant.caller, caller());
    assert_eq!(grant.route_grant.target, target);
    assert_eq!(grant.route_grant.workspace, WORKSPACE);
    assert_eq!(grant.route_grant.id, ROUTE_ID);
    assert_eq!(grant.route_grant.grant_epoch, 7);
    assert_eq!(grant.route_grant.issued_at_ms, NOW);
    assert_eq!(grant.route_grant.expires_at_ms, NOW + 60_000);
    assert_eq!(grant.route_grant.candidates, candidates.to_vec());
    assert_eq!(grant.route_grant.service.name.as_str(), "terminal");

    let signature = hex::decode_64(&grant.signature).expect("a 128-hex signature");
    signing()
        .verifying_key()
        .verify_strict(
            grant.canonical_message().as_bytes(),
            &Signature::from_bytes(&signature),
        )
        .expect("the console grant key signed the canonical message");
}

#[test]
fn an_unresolved_route_issues_no_grant() {
    let target = id(0xa1);
    let other = id(0xc3);
    let devices = [device(&target, Some("alpha")), device(&other, Some("beta"))];
    let allowed = [target.clone(), other.clone()];
    let request = v1("terminal");
    let holders = [target.clone(), other.clone()];
    let decisions = [
        // more than one holder: bounded, counted, never a guess
        route_v1(&request, &scope(&allowed, &devices), &holders, &|_| true),
        // nothing this token reaches
        route_v1(&request, &scope(&allowed, &devices), &[], &|_| true),
        // the profile refuses the one device
        route_v1(
            &request,
            &scope(std::slice::from_ref(&target), &devices),
            std::slice::from_ref(&target),
            &|_| false,
        ),
    ];
    for decision in decisions {
        assert_eq!(
            issue(&decision, service(&request), &[], 60_000),
            Err(GrantRefusal::NotResolved),
            "{decision:?} names no single device, so no route is issued"
        );
    }
    // A bare name keeps the inline path: no v1 route is minted for it either.
    let legacy = route_v1(
        &ResolveRequest::Legacy(json!(target)),
        &scope(&allowed, &devices),
        &holders,
        &|_| true,
    );
    assert_eq!(
        issue(&legacy, service(&request), &[], 60_000),
        Err(GrantRefusal::NotResolved)
    );
}

#[test]
fn a_grant_over_sixty_seconds_or_too_many_candidates_is_refused() {
    let target = id(0xa1);
    let (decision, request) = resolved(&target);
    let service = service(&request);

    assert_eq!(
        issue(&decision, service.clone(), &[], MAX_ROUTE_TTL_MS + 1),
        Err(GrantRefusal::BadTtl),
        "a route is not a seven-day grant"
    );
    assert_eq!(
        issue(&decision, service.clone(), &[], 0),
        Err(GrantRefusal::BadTtl)
    );
    let nine = (0..9)
        .map(|port| candidate(&format!("10.0.0.2:{}", 51820 + port)))
        .collect::<Vec<_>>();
    assert_eq!(
        issue(&decision, service.clone(), &nine, 60_000),
        Err(GrantRefusal::TooManyCandidates)
    );

    // The panel door never travels a mesh route.
    let panel_request = panel("frames");
    let panel_decision = route_v1(
        &panel_request,
        &scope(std::slice::from_ref(&target), &[device(&target, None)]),
        std::slice::from_ref(&target),
        &|_| true,
    );
    assert_eq!(
        issue(
            &panel_decision,
            summrise_protocol::ServiceRef::new(
                UriScheme::Panel,
                ServiceName::parse("frames").expect("a service name"),
            ),
            &[],
            60_000,
        ),
        Err(GrantRefusal::WrongDoor)
    );
}

#[test]
fn the_issued_grant_round_trips_as_v1() {
    let target = id(0xa1);
    let (decision, request) = resolved(&target);
    let grant = issue(
        &decision,
        service(&request),
        &[candidate("10.0.0.2:51820")],
        30_000,
    )
    .expect("a grant");

    assert!(grant.understood());
    let value = serde_json::to_value(&grant).expect("the grant is JSON");
    assert_eq!(
        RouteGrantEnvelope::from_value(&value).expect("the wire reader accepts it"),
        grant,
        "the issuer writes exactly the shape the P5-1 reader validates"
    );
}

#[test]
fn a_named_target_issues_the_same_signed_grant_without_a_decision() {
    let target = id(0xa1);
    let (_, request) = resolved(&target);
    let candidates = [candidate("10.0.0.2:51820")];

    let grant = issue_route_for(
        TargetGrantInput {
            target: &target,
            service: service(&request),
            workspace: WORKSPACE,
            caller: &caller(),
            grant_epoch: 7,
            id: ROUTE_ID,
            candidates: &candidates,
            now_ms: NOW,
            ttl_ms: PEER_ROUTE_TTL_MS,
        },
        &signing(),
    )
    .expect("a named target issues a grant");

    assert_eq!(grant.route_grant.target, target);
    assert_eq!(grant.route_grant.candidates, candidates.to_vec());
    let value = serde_json::to_value(&grant).expect("the grant is JSON");
    assert_eq!(
        RouteGrantEnvelope::from_value(&value).expect("the wire reader accepts it"),
        grant,
        "one validator, whether the target came from a decision or a door"
    );
}

#[test]
fn a_named_target_still_refuses_a_bad_lifetime_and_a_panel_service() {
    let target = id(0xa1);
    let (_, request) = resolved(&target);
    let candidates = [candidate("10.0.0.2:51820")];

    assert_eq!(
        issue_route_for(
            TargetGrantInput {
                target: &target,
                service: service(&request),
                workspace: WORKSPACE,
                caller: &caller(),
                grant_epoch: 7,
                id: ROUTE_ID,
                candidates: &candidates,
                now_ms: NOW,
                ttl_ms: 0,
            },
            &signing(),
        ),
        Err(GrantRefusal::BadTtl)
    );
    assert_eq!(
        issue_route_for(
            TargetGrantInput {
                target: &target,
                service: service(&request),
                workspace: WORKSPACE,
                caller: &caller(),
                grant_epoch: 7,
                id: ROUTE_ID,
                candidates: &candidates,
                now_ms: NOW,
                ttl_ms: MAX_ROUTE_TTL_MS + 1,
            },
            &signing(),
        ),
        Err(GrantRefusal::BadTtl)
    );
    // The panel door never travels a mesh route.
    assert_eq!(
        issue_route_for(
            TargetGrantInput {
                target: &target,
                service: summrise_protocol::ServiceRef::new(
                    UriScheme::Panel,
                    ServiceName::parse("frames").expect("a service name"),
                ),
                workspace: WORKSPACE,
                caller: &caller(),
                grant_epoch: 7,
                id: ROUTE_ID,
                candidates: &candidates,
                now_ms: NOW,
                ttl_ms: PEER_ROUTE_TTL_MS,
            },
            &signing(),
        ),
        Err(GrantRefusal::WrongDoor)
    );
}

// ---- the configured epoch subkey (Step 3 Commit 2) -------------------------------------------

use ed25519_dalek::SigningKey;
use summrise_protocol::SubkeyCertificate;

/// The epoch subkey a configured mint signs with, distinct from the root.
fn subkey_signing() -> SigningKey {
    SigningKey::from_bytes(&[0x61; 32])
}

/// The configured-subkey state the console loads: the key, its certificate and the floor.
fn configured(key: SigningKey, certificate: SubkeyCertificate) -> crate::assertion::Subkey {
    crate::assertion::Subkey {
        key,
        certificate,
        min_epoch: 0,
    }
}

/// One named-target input at `epoch`/`now_ms`, through the configured mint.
fn issued_with(
    epoch: u64,
    now_ms: u64,
    subkey: Option<&crate::assertion::Subkey>,
) -> Result<IssuedRoute, GrantRefusal> {
    let target = id(0xa1);
    let (_, request) = resolved(&target);
    let candidates = [candidate("10.0.0.2:51820")];
    let caller = caller();
    issue_route_for_configured(
        TargetGrantInput {
            target: &target,
            service: service(&request),
            workspace: WORKSPACE,
            caller: &caller,
            grant_epoch: epoch,
            id: ROUTE_ID,
            candidates: &candidates,
            now_ms,
            ttl_ms: PEER_ROUTE_TTL_MS,
        },
        &signing(),
        subkey,
    )
}

#[test]
fn a_configured_subkey_signs_the_route_after_its_chain_verifies() {
    let certificate =
        summrise_protocol::sign_subkey(&signing(), 7, &subkey_signing().verifying_key(), NOW);
    let subkey = configured(subkey_signing(), certificate.clone());

    let issued = issued_with(7, NOW, Some(&subkey)).expect("the chain verifies for the epoch");
    assert_eq!(issued.subkey, Some(certificate.clone()));
    let signature =
        Signature::from_bytes(&hex::decode_64(&issued.envelope.signature).expect("signature hex"));
    subkey_signing()
        .verifying_key()
        .verify_strict(issued.envelope.canonical_message().as_bytes(), &signature)
        .expect("the configured subkey signed the route");
    assert!(
        signing()
            .verifying_key()
            .verify_strict(issued.envelope.canonical_message().as_bytes(), &signature)
            .is_err(),
        "a subkey mint never carries the root's signature"
    );
}

#[test]
fn a_configured_subkey_that_does_not_chain_refuses_the_route_not_the_root_path() {
    let other_root = SigningKey::from_bytes(&[0x62; 32]);
    let other_key = SigningKey::from_bytes(&[0x63; 32]);
    let cases: [(&str, SubkeyCertificate, SigningKey); 4] = [
        (
            "certificate signed by another root",
            summrise_protocol::sign_subkey(&other_root, 7, &subkey_signing().verifying_key(), NOW),
            subkey_signing(),
        ),
        (
            "certificate epoch is not the route's epoch",
            summrise_protocol::sign_subkey(&signing(), 8, &subkey_signing().verifying_key(), NOW),
            subkey_signing(),
        ),
        (
            "the certificate does not name the configured key",
            summrise_protocol::sign_subkey(&signing(), 7, &subkey_signing().verifying_key(), NOW),
            other_key,
        ),
        (
            "expired certificate",
            summrise_protocol::sign_subkey(
                &signing(),
                7,
                &subkey_signing().verifying_key(),
                NOW - 8 * 24 * 60 * 60 * 1000,
            ),
            subkey_signing(),
        ),
    ];
    for (label, certificate, key) in cases {
        let subkey = configured(key, certificate);
        assert_eq!(
            issued_with(7, NOW, Some(&subkey)).map(|issued| issued.envelope),
            Err(GrantRefusal::SubkeyInvalid),
            "{label}: no root-signed fallback"
        );
    }
}

#[test]
fn no_configured_subkey_is_the_exact_root_signed_grant() {
    let configured = issued_with(7, NOW, None).expect("the root path always issues");
    let root = issue_route_for(
        TargetGrantInput {
            target: &id(0xa1),
            service: service(&resolved(&id(0xa1)).1),
            workspace: WORKSPACE,
            caller: &caller(),
            grant_epoch: 7,
            id: ROUTE_ID,
            candidates: &[candidate("10.0.0.2:51820")],
            now_ms: NOW,
            ttl_ms: PEER_ROUTE_TTL_MS,
        },
        &signing(),
    )
    .expect("the root path issues");
    assert_eq!(configured.subkey, None);
    assert_eq!(
        configured.envelope, root,
        "no subkey configured is the exact old call, signature included"
    );
}

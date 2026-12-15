//! The router leg: the console answer becomes the route the dialer reads.

use super::*;

// -------------------------------------------------------------------------------------------
// The route answer the door believes: a signed envelope plus an optional chained certificate.
// -------------------------------------------------------------------------------------------

/// **FLAG OFF IS THE TYPED `UNAVAILABLE`.** A resolved peer answer without a signed route means
/// the issuer could not mint one; the entry has nothing to dial and says so.
#[test]
fn a_console_answer_without_a_route_is_unavailable() {
    let answer = json!({ "resolution": "resolved", "device": target_peer() });
    assert_eq!(
        route_from_answer(200, &answer, &trust(), now()),
        Err(RouteRefusal::Unavailable)
    );
}

/// A refusal keeps its bare code: the door's policy refusal is `unknown`, everything else is
/// the router not being reachable.
#[test]
fn a_console_refusal_keeps_the_bare_code() {
    let refused = json!({ "error": "workspace_policy_denied" });
    assert_eq!(
        route_from_answer(403, &refused, &trust(), now()),
        Err(RouteRefusal::Unknown)
    );
    assert_eq!(
        route_from_answer(503, &json!({ "error": "unavailable" }), &trust(), now()),
        Err(RouteRefusal::Unavailable)
    );
}

/// A route this build cannot read whole is no route: never a partial grant.
#[test]
fn a_malformed_route_is_unavailable() {
    let answer = json!({ "route": { "route_grant": { "v": 2 }, "signature": "00" } });
    assert_eq!(
        route_from_answer(200, &answer, &trust(), now()),
        Err(RouteRefusal::Unavailable)
    );
}

// -------------------------------------------------------------------------------------------
// The epoch subkey: a route signed by the control role's revocable subkey, believed only
// when its certificate chains to the root the entry already pins.
// -------------------------------------------------------------------------------------------

#[test]
fn a_subkey_signed_route_is_believed_after_its_chain_verifies() {
    let (grant, certificate) = subkey_route_to(&target_peer(), 2);
    let believed = route_from_answer(200, &subkey_answer(&grant, &certificate), &trust(), now())
        .expect("the chain verifies");
    assert_eq!(believed.grant, grant);
    assert_eq!(believed.certificate, Some(certificate.clone()));
    assert_eq!(
        check_route(&believed, &trust(), &entry_peer(), now()),
        Ok(()),
        "the subkey's signature is the route's"
    );
}

#[test]
fn a_broken_subkey_chain_is_the_existing_unavailable() {
    let subkey = subkey_signing().verifying_key();
    let (grant, _) = subkey_route_to(&target_peer(), 2);
    let other_root = SigningKey::from_bytes(&[0x99; 32]);
    let cases = [
        (
            "bad root signature",
            summrise_protocol::sign_subkey(&other_root, 2, &subkey, now()),
            trust(),
        ),
        (
            "revoked epoch",
            summrise_protocol::sign_subkey(&root(), 2, &subkey, now()),
            SubkeyTrust {
                root_key: root().verifying_key(),
                min_epoch: 3,
            },
        ),
        (
            "epoch mismatch",
            summrise_protocol::sign_subkey(&root(), 3, &subkey, now()),
            trust(),
        ),
        (
            "expired",
            summrise_protocol::sign_subkey(&root(), 2, &subkey, 0),
            trust(),
        ),
    ];
    for (label, certificate, trust) in cases {
        assert_eq!(
            route_from_answer(200, &subkey_answer(&grant, &certificate), &trust, now()),
            Err(RouteRefusal::Unavailable),
            "{label}"
        );
    }
}

#[test]
fn a_subkey_signed_grant_without_its_certificate_is_not_believed() {
    let (grant, _) = subkey_route_to(&target_peer(), 2);
    let route = BelievedRoute {
        grant,
        certificate: None,
    };
    assert_eq!(
        check_route(&route, &trust(), &entry_peer(), now()),
        Err("bad_route"),
        "a subkey is never believed without the chain that names it"
    );
}

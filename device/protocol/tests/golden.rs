//! The wire's golden fixtures: each shape parses, and serializes back to the same value.
//!
//! A fixture is the contract a console and a device build against. If a field is renamed, omitted by
//! default, or made `null`, one of these fails before either side ships a wire the other cannot read.

use principal::{assertion_fixture, assertion_from, hex, proof_fixture, ASSERT_DEVICE};
use serde_json::Value;
use summrise_protocol::{
    AuthorityCredential, PrincipalCredential, PrincipalWireError, MAX_CREDENTIAL_BYTES,
    MAX_SERVICES,
};
use summrise_protocol::{
    CandidateKind, RouteCandidate, RouteError, RouteGrantEnvelope, RouteGrantV1,
    MAX_ROUTE_CANDIDATES, MAX_ROUTE_TTL_MS, ROUTE_VERSION,
};

#[path = "golden/principal.rs"]
mod principal;
#[path = "golden/resolve.rs"]
mod resolve;
#[path = "golden/token_scope.rs"]
mod token_scope;
#[path = "golden/wire.rs"]
mod wire;

fn fixture(name: &str) -> Value {
    let text =
        std::fs::read_to_string(format!("tests/fixtures/{name}")).expect("the fixture reads");
    serde_json::from_str(&text).expect("the fixture is JSON")
}

fn round_trip<T>(value: &Value) -> Value
where
    T: for<'de> serde::Deserialize<'de> + serde::Serialize,
{
    let parsed: T = serde_json::from_value(value.clone()).expect("the fixture parses");
    serde_json::to_value(parsed).expect("the value serializes")
}

#[test]
fn an_assertion_signature_does_not_verify_as_a_grant() {
    use ed25519_dalek::{Signer, SigningKey};
    use summrise_core::grant::{canonical_message as grant_message, verify, Grant, SignatureError};

    let key = SigningKey::from_bytes(&[0x22; 32]);
    let assertion = assertion_from(&assertion_fixture());
    let assertion_signature = key.sign(assertion.canonical_message().as_bytes());
    let signature = hex(&assertion_signature.to_bytes());

    // A grant whose members are the assertion's claims, as a confused reader might map them.
    let grant: Grant = serde_json::from_value(serde_json::json!({
        "device_id": assertion.workspace,
        "tools": ["files.read", "terminal.create"],
        "expires_at_ms": assertion.expires_at_ms,
        "allow_destructive": assertion.allow_destructive,
        "nonce": assertion.nonce,
        "grant_epoch": assertion.grant_epoch,
    }))
    .expect("a grant");

    assert_ne!(
        assertion.canonical_message(),
        grant_message(&grant),
        "the two documents are distinct before any signature is checked"
    );
    assert_eq!(
        verify(&grant, &signature, &key.verifying_key()),
        Err(SignatureError::BadSignature),
        "a signature over a principal assertion is not a grant signature"
    );

    // The positive control: the same key does verify a real grant signature, so the refusal above
    // is the document, not a broken key.
    let grant_signature = key.sign(grant_message(&grant).as_bytes());
    assert_eq!(
        verify(
            &grant,
            &hex(&grant_signature.to_bytes()),
            &key.verifying_key()
        ),
        Ok(()),
        "the grant verifier works for a grant"
    );
}

#[test]
fn one_authority_credential_per_frame_and_never_two() {
    let credential = serde_json::json!({
        "assertion": assertion_fixture(),
        "proof": proof_fixture(),
    });
    let grant = serde_json::json!({
        "grant": {
            "device_id": ASSERT_DEVICE,
            "tools": ["files.read"],
            "expires_at_ms": 1_700_000_000_000u64,
            "allow_destructive": false,
        },
        "signature": "ab".repeat(64),
    });
    let token = serde_json::json!({
        "token_id": "tok-1",
        "device_id": "ab12",
        "scopes": ["files.read"],
        "allow_destructive": false,
    });

    assert!(
        matches!(
            AuthorityCredential::from_value(&serde_json::json!({ "id": 1 })),
            Ok(None)
        ),
        "no authority member is not an error"
    );
    assert!(matches!(
        AuthorityCredential::from_value(&serde_json::json!({ "principal": credential })),
        Ok(Some(AuthorityCredential::Principal(_)))
    ));
    assert!(matches!(
        AuthorityCredential::from_value(&serde_json::json!({ "grant": grant })),
        Ok(Some(AuthorityCredential::Grant(_)))
    ));
    assert!(matches!(
        AuthorityCredential::from_value(&serde_json::json!({ "token": token })),
        Ok(Some(AuthorityCredential::Token(_)))
    ));

    for (why, value) in [
        (
            "an assertion and a grant never share a frame",
            serde_json::json!({ "principal": credential, "grant": grant }),
        ),
        (
            "an assertion and a token never share a frame",
            serde_json::json!({ "principal": credential, "token": token }),
        ),
        (
            "a grant and a token never share a frame",
            serde_json::json!({ "grant": grant, "token": token }),
        ),
    ] {
        assert!(
            matches!(
                AuthorityCredential::from_value(&value),
                Err(PrincipalWireError::Malformed)
            ),
            "{why}"
        );
    }

    // A credential larger than the wire cap is refused even when every member validates.
    let mut oversized = credential.clone();
    oversized["assertion"]["assertion"]["services"] = Value::Array(
        (0..MAX_SERVICES)
            .map(|n| Value::String(format!("s{n:03}.{}", "a".repeat(59))))
            .collect(),
    );
    let parsed = PrincipalCredential::from_value(&oversized);
    assert_eq!(
        parsed,
        Err(PrincipalWireError::Malformed),
        "more than {MAX_CREDENTIAL_BYTES} bytes is not a credential"
    );
}

#[test]
fn the_wire_error_set_is_closed_and_fieldless() {
    let all = [
        PrincipalWireError::UnsupportedVersion,
        PrincipalWireError::Malformed,
        PrincipalWireError::BadSignature,
    ];
    for (index, left) in all.iter().enumerate() {
        for right in &all[index + 1..] {
            assert_ne!(
                left.to_string(),
                right.to_string(),
                "each variant names one distinct refusal"
            );
        }
        // Fieldless: one value per variant, copied freely, compared by value.
        let copied = *left;
        assert_eq!(copied, *left);
    }
}

// ---- RouteGrant v1: the signed fact that says where one peer may dial another ----

/// The fixture's caller: a 64-lowercase-hex peer id.
const ROUTE_CALLER: &str = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";

/// The fixture's target: a different 64-lowercase-hex peer id.
const ROUTE_TARGET: &str = "b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2";

/// The fixture's workspace: 32 lowercase hex characters.
const ROUTE_WORKSPACE: &str = "0123456789abcdef0123456789abcdef";

fn route_fixture() -> Value {
    fixture("route_v1.json")
}

#[test]
fn a_route_grant_v1_round_trips_and_revalidates() {
    let value = route_fixture();
    let parsed: RouteGrantEnvelope =
        serde_json::from_value(value.clone()).expect("the route parses");
    assert!(parsed.understood(), "v1 is understood");
    assert_eq!(
        parsed.route_grant.service.scheme,
        summrise_protocol::service::UriScheme::Mcp,
        "the fixture names this door's scheme"
    );
    assert_eq!(
        serde_json::to_value(&parsed).expect("serializes"),
        value,
        "the route round-trips"
    );

    // Serde re-applies the id rule instead of trusting the wire.
    let mut corrupted = value;
    corrupted["route_grant"]["caller"] = Value::String("A".repeat(64));
    assert_eq!(
        RouteGrantEnvelope::from_value(&corrupted),
        Err(RouteError::Malformed),
        "an uppercase peer id is refused on read"
    );
}

#[test]
fn an_unknown_route_version_is_refused_whole() {
    let mut value = route_fixture();
    value["route_grant"]["v"] = Value::from(ROUTE_VERSION + 1);
    assert_eq!(
        RouteGrantEnvelope::from_value(&value),
        Err(RouteError::UnsupportedVersion),
        "a route is never partially read at an unknown version"
    );

    // The version is decided before any member: a v2 body missing a v1 member is still
    // unsupported, not malformed.
    value["route_grant"]
        .as_object_mut()
        .expect("an object")
        .remove("workspace");
    assert_eq!(
        RouteGrantEnvelope::from_value(&value),
        Err(RouteError::UnsupportedVersion),
        "no member of an unknown version is believed"
    );
}

#[test]
fn a_partial_v1_grant_is_rejected() {
    for member in [
        "id",
        "workspace",
        "caller",
        "target",
        "service",
        "grant_epoch",
        "issued_at_ms",
        "expires_at_ms",
        "candidates",
    ] {
        let mut value = route_fixture();
        value["route_grant"]
            .as_object_mut()
            .expect("an object")
            .remove(member);
        assert_eq!(
            RouteGrantEnvelope::from_value(&value),
            Err(RouteError::Malformed),
            "a grant without {member} is not v1"
        );
    }

    let mut mistyped = route_fixture();
    mistyped["route_grant"]["grant_epoch"] = Value::String("3".to_owned());
    assert_eq!(
        RouteGrantEnvelope::from_value(&mistyped),
        Err(RouteError::Malformed),
        "the epoch is a number"
    );

    let mut over = route_fixture();
    let one = over["route_grant"]["candidates"][0].clone();
    over["route_grant"]["candidates"] =
        Value::Array((0..=MAX_ROUTE_CANDIDATES).map(|_| one.clone()).collect());
    assert_eq!(
        RouteGrantEnvelope::from_value(&over),
        Err(RouteError::Malformed),
        "more than eight candidates is malformed"
    );

    let mut bad_addr = route_fixture();
    bad_addr["route_grant"]["candidates"][0]["addr"] = Value::String("10.0.0.2".to_owned());
    assert_eq!(
        RouteGrantEnvelope::from_value(&bad_addr),
        Err(RouteError::Malformed),
        "a candidate is a socket address, not a bare host"
    );
}

#[test]
fn a_route_grant_needs_at_least_one_candidate() {
    // A grant with no candidate names nowhere to dial: it is a route that cannot route, so it is
    // refused at the wire instead of being issued and then failing at the dialer.
    let mut value = route_fixture();
    value["route_grant"]["candidates"] = Value::Array(Vec::new());
    assert_eq!(
        RouteGrantEnvelope::from_value(&value),
        Err(RouteError::Malformed),
        "an empty candidate list is not a route"
    );
}

#[test]
fn a_tampered_candidate_or_signature_is_bad_signature() {
    let value = route_fixture();
    let parsed = RouteGrantEnvelope::from_value(&value).expect("the fixture parses");

    // The signature covers the canonical message. A changed candidate changes those bytes, so the
    // stored signature no longer describes the grant a reader would dial.
    let mut tampered = parsed.route_grant.clone();
    tampered.candidates[0].addr = "10.0.0.9:51820".to_owned();
    assert_ne!(
        tampered.canonical_message(),
        parsed.canonical_message(),
        "a tampered candidate is outside the signed message"
    );
    assert_eq!(tampered.candidates[0].kind, CandidateKind::Udp);

    // A signature member that is not 128 lowercase hex is refused as BadSignature, never guessed.
    for bad in [
        Value::String("00".to_owned()),
        Value::String("AB".repeat(64)),
        Value::from(7),
    ] {
        let mut value = value.clone();
        value["signature"] = bad;
        assert_eq!(
            RouteGrantEnvelope::from_value(&value),
            Err(RouteError::BadSignature),
            "a malformed signature is not a route"
        );
    }
}

#[test]
fn an_expiry_over_sixty_seconds_is_malformed() {
    let mut value = route_fixture();
    let issued = value["route_grant"]["issued_at_ms"]
        .as_u64()
        .expect("a number");
    value["route_grant"]["expires_at_ms"] = Value::from(issued + MAX_ROUTE_TTL_MS + 1);
    assert_eq!(
        RouteGrantEnvelope::from_value(&value),
        Err(RouteError::Malformed),
        "a route lives at most sixty seconds"
    );

    value["route_grant"]["expires_at_ms"] = Value::from(issued + MAX_ROUTE_TTL_MS);
    assert!(
        RouteGrantEnvelope::from_value(&value).is_ok(),
        "exactly sixty seconds is allowed"
    );
}

#[test]
fn an_inverted_or_empty_lifetime_is_malformed() {
    let mut value = route_fixture();
    let issued = value["route_grant"]["issued_at_ms"]
        .as_u64()
        .expect("a number");
    for expires in [issued, issued - 1] {
        value["route_grant"]["expires_at_ms"] = Value::from(expires);
        assert_eq!(
            RouteGrantEnvelope::from_value(&value),
            Err(RouteError::Malformed),
            "a route must expire after it was issued, not at or before it"
        );
    }
}

#[test]
fn a_panel_scheme_is_wrong_door_before_any_lookup() {
    let mut value = route_fixture();
    value["route_grant"]["service"]["scheme"] = Value::String("panel".to_owned());
    value["route_grant"]["service"]["name"] = Value::String(ROUTE_TARGET.to_owned());
    assert_eq!(
        RouteGrantEnvelope::from_value(&value),
        Err(RouteError::WrongDoor),
        "panel:// is the panel door's scheme"
    );
}

#[test]
fn a_caller_equal_to_target_is_malformed() {
    let mut value = route_fixture();
    value["route_grant"]["target"] = Value::String(ROUTE_CALLER.to_owned());
    assert_eq!(
        RouteGrantEnvelope::from_value(&value),
        Err(RouteError::Malformed),
        "a route names two different peers"
    );
}

#[test]
fn a_foreign_workspace_never_appears_in_an_error() {
    let peer = ROUTE_CALLER;
    for error in [
        RouteError::UnsupportedVersion,
        RouteError::Malformed,
        RouteError::BadSignature,
        RouteError::EpochStale,
        RouteError::Expired,
        RouteError::TargetMismatch,
        RouteError::CallerMismatch,
        RouteError::WrongDoor,
    ] {
        let text = error.to_string();
        assert!(
            !text.contains(ROUTE_WORKSPACE) && !text.contains(peer) && !text.contains(ROUTE_TARGET),
            "{text:?} names nothing from another workspace"
        );
    }
}

#[test]
fn the_route_golden_fixture_bytes_are_stable() {
    let text = std::fs::read_to_string("tests/fixtures/route_v1.json").expect("the fixture reads");
    let value: Value = serde_json::from_str(&text).expect("the fixture is JSON");
    let rebuilt =
        serde_json::to_value(RouteGrantEnvelope::from_value(&value).expect("the route parses"))
            .expect("serializes");
    assert_eq!(
        serde_json::to_string(&rebuilt).expect("bytes"),
        text.trim(),
        "the fixture is the byte shape this build writes"
    );

    // The body and one candidate are also readable on their own, and write the same bytes.
    let grant = RouteGrantV1::from_value(&value["route_grant"]).expect("the grant parses");
    assert_eq!(
        serde_json::to_value(&grant).expect("serializes"),
        value["route_grant"]
    );
    let candidate = RouteCandidate::from_value(&value["route_grant"]["candidates"][0])
        .expect("a candidate parses");
    assert_eq!(
        serde_json::to_value(&candidate).expect("serializes"),
        value["route_grant"]["candidates"][0]
    );
}

//! The hello module's tests: the signed message, the challenge echoes, the binding and
//! signature refusals, and the frame readings.
//!
//! Split from `hello.rs` (sixth cut, the last). It is the same module, `hello::tests`, moved
//! to a file; its `use super::*;` still reaches the parent.

use std::collections::HashMap;

use super::*;

/// A fixed binding for tests that do not care which connection the hello was made on.
const BINDING: [u8; BINDING_BYTES] = [7u8; BINDING_BYTES];

fn challenge(byte: u8) -> Challenge {
    Challenge::from_bytes([byte; CHALLENGE_BYTES])
}

#[test]
fn the_signed_message_is_the_documented_bytes() {
    let challenge = challenge(0x0f);

    assert_eq!(
        Hello::signed_message("peer-a", &challenge, &BINDING),
        format!(
            "hello\npeer-a\n{}\n{}",
            "0f".repeat(CHALLENGE_BYTES),
            "07".repeat(BINDING_BYTES)
        )
        .into_bytes(),
        "the binding is the FOURTH line, and it is what pins the signature to one connection"
    );
}

#[test]
fn a_challenge_matches_only_the_same_bytes() {
    assert!(challenge(1).matches(&challenge(1)));
    assert!(!challenge(1).matches(&challenge(2)));
}

#[test]
fn a_fresh_challenge_is_not_the_same_twice() {
    assert_ne!(Challenge::generate().bytes, Challenge::generate().bytes);
}

#[test]
fn a_hello_verifies_for_the_peer_it_names() {
    let identity = Identity::generate();
    let challenge = Challenge::generate();
    let hello = Hello::sign(&identity, "peer-a", &challenge, &BINDING);

    hello
        .verify(&identity.public_bytes(), &challenge, &BINDING)
        .expect("the signer's own pin verifies the hello");
}

#[test]
fn a_hello_does_not_verify_for_another_connections_challenge() {
    let identity = Identity::generate();
    let hello = Hello::sign(&identity, "peer-a", &challenge(1), &BINDING);

    assert_eq!(
        hello.verify(&identity.public_bytes(), &challenge(2), &BINDING),
        Err(HelloError::ChallengeMismatch),
        "the challenge belongs to the connection, not to the hello"
    );
}

#[test]
fn a_hello_for_another_peer_id_does_not_verify() {
    let identity = Identity::generate();
    let challenge = Challenge::generate();
    let mut hello = Hello::sign(&identity, "peer-a", &challenge, &BINDING);
    hello.peer_id_hex = "peer-b".to_string();

    assert_eq!(
        hello.verify(&identity.public_bytes(), &challenge, &BINDING),
        Err(HelloError::BadSignature),
        "the peer id is covered by the signature"
    );
}

#[test]
fn a_hello_signed_by_another_key_does_not_verify() {
    let allowed = Identity::generate();
    let attacker = Identity::generate();
    let challenge = Challenge::generate();
    let hello = Hello::sign(&attacker, "peer-a", &challenge, &BINDING);

    assert_eq!(
        hello.verify(&allowed.public_bytes(), &challenge, &BINDING),
        Err(HelloError::BadSignature)
    );
}

#[test]
fn a_hello_with_a_malformed_signature_is_refused() {
    let identity = Identity::generate();
    let challenge = Challenge::generate();
    let mut hello = Hello::sign(&identity, "peer-a", &challenge, &BINDING);
    hello.sig = "zz".to_string();

    assert!(matches!(
        hello.verify(&identity.public_bytes(), &challenge, &BINDING),
        Err(HelloError::Malformed(_))
    ));
}

#[test]
fn a_hello_without_a_challenge_field_is_refused() {
    let identity = Identity::generate();
    let challenge = Challenge::generate();
    let hello = Hello::sign(&identity, "peer-a", &challenge, &BINDING);
    let mut value = serde_json::to_value(&hello).expect("a hello value");
    value
        .as_object_mut()
        .expect("a hello is an object")
        .remove("challenge");

    assert!(
        serde_json::from_value::<Hello>(value).is_err(),
        "a hello that names no challenge cannot be checked against this connection"
    );
}

#[test]
fn unknown_fields_are_refused_by_hello_and_challenge() {
    let identity = Identity::generate();
    let challenge = Challenge::generate();
    let hello = Hello::sign(&identity, "peer-a", &challenge, &BINDING);

    let mut hello_value = serde_json::to_value(&hello).expect("a hello value");
    hello_value["extra"] = serde_json::json!(true);
    assert!(
        serde_json::from_value::<Hello>(hello_value).is_err(),
        "the hello wire has no room for fields the verifier ignores"
    );

    let mut challenge_value = serde_json::to_value(challenge).expect("a challenge value");
    challenge_value["extra"] = serde_json::json!(true);
    assert!(
        serde_json::from_value::<Challenge>(challenge_value).is_err(),
        "the challenge wire has no room for fields the verifier ignores"
    );
}

#[test]
fn a_frame_that_is_not_a_hello_is_refused() {
    let frame = Frame {
        kind: Kind::Ping,
        id: 1,
        payload: serde_json::json!({}),
    };
    assert_eq!(Hello::from_frame(&frame), Err(HelloError::NotFirstFrame));
}

#[test]
fn a_hello_round_trips_through_its_frame() {
    let identity = Identity::generate();
    let challenge = Challenge::generate();
    let hello = Hello::sign(&identity, "peer-a", &challenge, &BINDING);
    let frame = hello.to_frame().expect("a hello frame");

    assert_eq!(frame.kind, Kind::Hello);
    assert_eq!(frame.id, 0);
    assert_eq!(Hello::from_frame(&frame), Ok(hello));
}

#[test]
fn a_challenge_round_trips_through_its_frame() {
    let challenge = Challenge::generate();
    let frame = challenge.to_frame().expect("a challenge frame");

    assert_eq!(frame.kind, Kind::Challenge);
    assert_eq!(frame.id, 0);
    assert_eq!(Challenge::from_frame(&frame), Ok(challenge));

    let not_a_challenge = Frame {
        kind: Kind::Hello,
        id: 0,
        payload: frame.payload,
    };
    assert_eq!(
        Challenge::from_frame(&not_a_challenge),
        Err(HelloError::NotChallenge)
    );
}

#[test]
fn the_resolver_maps_a_peer_id_to_its_pin() {
    let identity = Identity::generate();
    let key = identity.public_bytes();
    let resolver = HashMap::from([("peer-a".to_string(), key)]);

    assert_eq!(resolver.resolve("peer-a"), Some(key));
    assert_eq!(resolver.resolve("peer-b"), None);
}

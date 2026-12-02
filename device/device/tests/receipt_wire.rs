//! Cross-language parity: one committed, device-signed envelope that Rust and Node must both
//! accept byte-for-byte. The fixture is a fixed artifact; nothing here signs at test time.
//!
//! The seed is the same `[0x5a; 32]` the Node verifier tests derive their PKCS#8 key from, so the
//! public half is the `device_id` inside the fixture. Pinning BOTH the 128-hex signature and the
//! canonical message bytes means either implementation drifting (character-vs-byte length, arg
//! record spelling, boolean/hex case, field order) fails loudly instead of silently re-signing.

use ed25519_dalek::SigningKey;
use summrise_core::receipt::{
    canonical_message, verify, OutputScope, ReceiptEnvelope, ReceiptFacts, ReceiptState,
};
use summrise_mesh::keys::hex_encode;

const FIXTURE: &str = include_str!("../../../scripts/fixtures/receipt-v1.json");

/// The exact signature generated once for the committed facts (128 lowercase hex characters).
const PINNED_SIGNATURE: &str =
    "95753c79d3bf3e09ec988ad5f795721a7b6a5fb890097915b51295d4db8c6bcd7a992af2d98b6fba7fb83864ccf0a609a7edc68ad13d05e1f2f394beb58f7909";

/// Hex of the exact canonical byte sequence the fixture's facts encode. It is pinned here (not as
/// an extra JSON key) because `ReceiptEnvelope` uses `deny_unknown_fields` and a v1 envelope must
/// stay directly verifiable by both CLIs; the Node test pins the identical string.
const PINNED_CANONICAL_MESSAGE_HEX: &str = "73756d6d726973652d726563656970742d76310a6465766963653d36343a306437353530373534653038303061356432333765656635383236303335373636623962336535613135383638613934306162323839393538373838653362300a72756e3d32313a72756e2d74362d63726f73732d6c616e67756167650a636f6d6d616e643d31373a6563686f206f6e650a6563686f2074776f0a617267733d313a320a353a610a623a630a353a706c61696e0a657869743d313a300a74696d65645f6f75743d353a66616c73650a6475726174696f6e5f6d733d343a313230300a737461727465645f61745f6d733d31333a313730303030303030303030300a7374646f75745f62797465733d343a393939390a7374646572725f62797465733d313a330a6f75747075745f7368613235363d36343a306663336666343836326535396631306665663863626463623532343139376436616166346635393131656233343666636666363135666437323034306434370a6f75747075745f73636f70653d31393a73637275626265642d707265766965772d76310a7472756e63617465643d343a747275650a7265717565737465645f62793d313a2d0a6973737565645f61745f6d733d31333a313730303030303030303132330a";

/// The public half of the fixed seed: the device id a verifier must be given.
const EXPECTED_DEVICE_ID: &str = "0d7550754e0800a5d237eef5826035766b9b3e5a15868a940ab289958788e3b0";

#[test]
fn the_committed_fixture_verifies_and_matches_the_canonical_bytes() {
    let envelope: ReceiptEnvelope =
        serde_json::from_str(FIXTURE).expect("the committed fixture is a v1 envelope");
    let key = SigningKey::from_bytes(&[0x5a; 32]);

    // Verification is independent of the pins below: a bad signature cannot be masked by them.
    let verdict =
        verify(&envelope, &key.verifying_key()).expect("the committed signature verifies");
    assert_eq!(verdict.state, ReceiptState::Succeeded);
    assert!(verdict.signature_valid);

    // The pinned wire identity and signature catch regeneration drift.
    assert_eq!(envelope.facts.device_id, EXPECTED_DEVICE_ID);
    assert_eq!(envelope.signature, PINNED_SIGNATURE);
    assert_eq!(envelope.signature.len(), 128);

    // The canonical bytes are rebuilt from the fixture facts and compared to the pinned hex, so a
    // future change to record order, byte-length prefixes or value spelling fails this test.
    let message = canonical_message(&envelope.facts).expect("the fixture facts are valid");
    assert_eq!(hex_encode(message.as_bytes()), PINNED_CANONICAL_MESSAGE_HEX);

    // The fixture exercises the awkward value shapes the byte contract exists for.
    assert!(envelope.facts.command.contains('\n'), "multiline command");
    assert!(
        envelope
            .facts
            .args
            .iter()
            .any(|arg| arg.contains('\n') && arg.contains(':')),
        "an arg carrying both a newline and a colon"
    );
    assert_eq!(envelope.facts.requested_by, "-");
    assert_eq!(envelope.facts.exit_code, Some(0));
    assert!(!envelope.facts.timed_out);
    // Observed byte counts are lower bounds larger than any preview, so truncation is honest.
    assert!(envelope.facts.truncated);
    assert!(envelope.facts.stdout_bytes >= envelope.facts.stderr_bytes);
}

#[test]
fn the_committed_fixture_carries_no_key_path_or_preview_bytes() {
    // A signed receipt binds a digest, never the scrubbed preview or the device seed.
    assert!(
        !FIXTURE.contains("Bearer"),
        "no credential-shaped preview on the wire"
    );
    assert!(!FIXTURE.contains("srm_"), "no token shape on the wire");
    assert!(!FIXTURE.contains("/home/"), "no host path on the wire");
    assert!(
        !FIXTURE.contains(&hex_encode(&[0x5a; 32])),
        "no seed on the wire"
    );
}

// Canonical-only byte edges that cannot all fit in one signed fixture. They are pinned here and in
// the Node test with the SAME hex strings, so either canonicalizer drifting on an arg count, an
// i32 extreme or an absent optional fails without any signing at test time.
const VECTOR_ZERO_ARGS_HEX: &str = "73756d6d726973652d726563656970742d76310a6465766963653d31363a74362d766563746f722d6465766963650a72756e3d31333a74362d766563746f722d72756e0a636f6d6d616e643d363a766563746f720a617267733d313a300a657869743d313a300a74696d65645f6f75743d353a66616c73650a6475726174696f6e5f6d733d313a310a737461727465645f61745f6d733d313a320a7374646f75745f62797465733d313a330a7374646572725f62797465733d313a340a6f75747075745f7368613235363d343a6e6f6e650a6f75747075745f73636f70653d343a6e6f6e650a7472756e63617465643d353a66616c73650a7265717565737465645f62793d313a2d0a6973737565645f61745f6d733d313a350a";
const VECTOR_TEN_ARGS_HEX: &str = "73756d6d726973652d726563656970742d76310a6465766963653d31363a74362d766563746f722d6465766963650a72756e3d31333a74362d766563746f722d72756e0a636f6d6d616e643d363a766563746f720a617267733d323a31300a323a61300a323a61310a323a61320a323a61330a323a61340a323a61350a323a61360a323a61370a323a61380a323a61390a657869743d313a300a74696d65645f6f75743d353a66616c73650a6475726174696f6e5f6d733d313a310a737461727465645f61745f6d733d313a320a7374646f75745f62797465733d313a330a7374646572725f62797465733d313a340a6f75747075745f7368613235363d343a6e6f6e650a6f75747075745f73636f70653d343a6e6f6e650a7472756e63617465643d353a66616c73650a7265717565737465645f62793d313a2d0a6973737565645f61745f6d733d313a350a";
const VECTOR_I32_MIN_HEX: &str = "73756d6d726973652d726563656970742d76310a6465766963653d31363a74362d766563746f722d6465766963650a72756e3d31333a74362d766563746f722d72756e0a636f6d6d616e643d363a766563746f720a617267733d313a310a313a780a657869743d31313a2d323134373438333634380a74696d65645f6f75743d353a66616c73650a6475726174696f6e5f6d733d313a310a737461727465645f61745f6d733d313a320a7374646f75745f62797465733d313a330a7374646572725f62797465733d313a340a6f75747075745f7368613235363d343a6e6f6e650a6f75747075745f73636f70653d343a6e6f6e650a7472756e63617465643d353a66616c73650a7265717565737465645f62793d313a2d0a6973737565645f61745f6d733d313a350a";
const VECTOR_ABSENT_OPTIONALS_HEX: &str = "73756d6d726973652d726563656970742d76310a6465766963653d31363a74362d766563746f722d6465766963650a72756e3d31333a74362d766563746f722d72756e0a636f6d6d616e643d363a766563746f720a617267733d313a310a313a780a657869743d343a6e6f6e650a74696d65645f6f75743d353a66616c73650a6475726174696f6e5f6d733d313a310a737461727465645f61745f6d733d313a320a7374646f75745f62797465733d313a330a7374646572725f62797465733d313a340a6f75747075745f7368613235363d343a6e6f6e650a6f75747075745f73636f70653d343a6e6f6e650a7472756e63617465643d353a66616c73650a7265717565737465645f62793d313a2d0a6973737565645f61745f6d733d313a350a";

fn vector_base() -> ReceiptFacts {
    ReceiptFacts {
        device_id: "t6-vector-device".to_owned(),
        run_id: "t6-vector-run".to_owned(),
        command: "vector".to_owned(),
        args: vec!["x".to_owned()],
        exit_code: Some(0),
        timed_out: false,
        duration_ms: 1,
        started_at_ms: 2,
        stdout_bytes: 3,
        stderr_bytes: 4,
        output_sha256: None,
        output_scope: OutputScope::None,
        truncated: false,
        requested_by: "-".to_owned(),
        issued_at_ms: 5,
    }
}

#[test]
fn canonical_only_vectors_pin_the_cross_language_byte_edges() {
    let mut zero = vector_base();
    zero.args.clear();
    assert_eq!(
        hex_encode(canonical_message(&zero).expect("vector").as_bytes()),
        VECTOR_ZERO_ARGS_HEX
    );

    let mut ten = vector_base();
    ten.args = (0..10).map(|i| format!("a{i}")).collect();
    assert_eq!(
        hex_encode(canonical_message(&ten).expect("vector").as_bytes()),
        VECTOR_TEN_ARGS_HEX
    );

    let mut i32_min = vector_base();
    i32_min.exit_code = Some(i32::MIN);
    assert_eq!(
        hex_encode(canonical_message(&i32_min).expect("vector").as_bytes()),
        VECTOR_I32_MIN_HEX
    );

    let mut absent = vector_base();
    absent.exit_code = None;
    assert_eq!(
        hex_encode(canonical_message(&absent).expect("vector").as_bytes()),
        VECTOR_ABSENT_OPTIONALS_HEX
    );
}

//! The wire's basic shapes: frames and control state, peer revocations, answers and
//! service URIs, and enrollment.
//!
//! The first cluster carved out of `tests/golden.rs`; the assertions are verbatim.

use serde_json::Value;
use summrise_protocol::enrollment::{
    Enrollment, EnrollmentEnvelope, EnrollmentError, EnrollmentV1, ENROLLMENT_VERSION,
};
use summrise_protocol::revocations::{
    PeerRevocationsV1, RevocationsError, MAX_REVOKED_PEERS, REVOCATIONS_VERSION,
};
use summrise_protocol::{
    Answer, Body, ControlStateV1, Frame, ServiceRef, ServiceUri, CONTROL_STATE_VERSION,
};

use super::principal::{assertion_fixture, proof_fixture};
use super::{fixture, round_trip};

#[test]
fn every_frame_fixture_round_trips() {
    for name in [
        "call_token.json",
        "events.json",
        "follow.json",
        "unsubscribe.json",
    ] {
        let value = fixture(name);
        assert_eq!(round_trip::<Frame>(&value), value, "{name} round-trips");
    }
}

#[test]
fn a_frame_without_control_is_the_legacy_shape() {
    let frame = Frame::call(1, serde_json::json!({ "jsonrpc": "2.0" }));
    let value = serde_json::to_value(&frame).expect("serializes");
    assert_eq!(
        value,
        serde_json::json!({ "id": 1, "mcp": { "jsonrpc": "2.0" } })
    );
    assert_eq!(round_trip::<Frame>(&value), value);
}

#[test]
fn an_old_device_ignores_the_new_member() {
    let legacy = fixture("call_token.json");
    let parsed: Frame = serde_json::from_value(legacy.clone()).expect("an old frame parses");
    assert!(parsed.principal.is_none(), "no member means no credential");
    assert_eq!(
        serde_json::to_value(parsed).expect("serializes"),
        legacy,
        "an old frame serializes byte-for-byte as before"
    );

    let mut carried = legacy.clone();
    carried["principal"] = serde_json::json!({
        "assertion": assertion_fixture(),
        "proof": proof_fixture(),
    });
    let parsed: Frame = serde_json::from_value(carried.clone()).expect("the member parses");
    assert!(parsed.principal.is_some());
    assert_eq!(
        serde_json::to_value(parsed).expect("serializes"),
        carried,
        "the whole credential rides on one frame member"
    );
}

#[test]
fn a_control_state_v1_round_trips_and_revalidates() {
    let value = fixture("control_state_v1.json");
    assert_eq!(round_trip::<Frame>(&value), value);
    let control = value["control"].clone();
    let parsed: ControlStateV1 = serde_json::from_value(control.clone()).expect("valid v1");
    assert_eq!(parsed.v, CONTROL_STATE_VERSION);
    assert_eq!(serde_json::to_value(parsed).expect("serializes"), control);
}

#[test]
fn an_unknown_control_state_version_is_refused_whole() {
    let mut value = fixture("control_state_v1.json");
    value["control"]["v"] = serde_json::json!(2);
    assert!(
        serde_json::from_value::<Frame>(value.clone()).is_err(),
        "a version this build does not know is refused whole"
    );
    assert!(
        serde_json::from_value::<ControlStateV1>(value["control"].clone()).is_err(),
        "the body refuses it directly too"
    );
}

#[test]
fn the_control_canonical_message_changes_with_every_field() {
    let sig = "11".repeat(64);
    let base = ControlStateV1::new(&"ab".repeat(16), 3, 1_700_000_000_000, &sig).expect("valid v1");
    let message = base.canonical_message();
    assert_eq!(
        message,
        format!("control\n1\n{}\n3\n1700000000000", "ab".repeat(16))
    );
    for changed in [
        ControlStateV1::new(&"cd".repeat(16), 3, 1_700_000_000_000, &sig).expect("valid"),
        ControlStateV1::new(&"ab".repeat(16), 4, 1_700_000_000_000, &sig).expect("valid"),
        ControlStateV1::new(&"ab".repeat(16), 3, 1_700_000_000_001, &sig).expect("valid"),
    ] {
        assert_ne!(changed.canonical_message(), message);
    }
}

#[test]
fn a_malformed_control_state_is_refused() {
    let mut value = fixture("control_state_v1.json");
    value["control"]["workspace"] = serde_json::json!("AB");
    assert!(serde_json::from_value::<Frame>(value).is_err());
}

// ---- PeerRevocations v1: the signed, monotonic full snapshot of revoked peer ids ----

fn revocations_fixture() -> Value {
    fixture("revocations_v1.json")
}

fn revoked_body(value: &Value) -> Value {
    value["revocations"].clone()
}

fn parse_revocations(value: &Value) -> Result<PeerRevocationsV1, RevocationsError> {
    PeerRevocationsV1::from_value(&revoked_body(value))
}

#[test]
fn a_revocation_v1_round_trips_and_revalidates() {
    let value = revocations_fixture();
    assert_eq!(round_trip::<Frame>(&value), value, "the frame round-trips");
    let parsed = parse_revocations(&value).expect("the fixture is a valid v1");
    assert_eq!(parsed.v, REVOCATIONS_VERSION);
    assert_eq!(parsed.revocation_epoch, 3);
    assert_eq!(
        parsed.peer_ids(),
        ["11".repeat(32), "aa".repeat(32),],
        "the list is kept in its canonical order"
    );
    assert!(parsed.is_revoked(&"aa".repeat(32)));
    assert!(!parsed.is_revoked(&"bb".repeat(32)));
    assert_eq!(
        serde_json::to_value(&parsed).expect("serializes"),
        revoked_body(&value),
        "the validated value is byte-identical to the fixture's body"
    );
}

#[test]
fn an_unknown_revocation_version_is_refused_whole() {
    let mut value = revocations_fixture();
    value["revocations"]["v"] = serde_json::json!(REVOCATIONS_VERSION + 1);
    assert_eq!(
        parse_revocations(&value),
        Err(RevocationsError::UnsupportedVersion),
        "a version this build does not know is refused before any member is read"
    );
    assert!(
        serde_json::from_value::<Frame>(value).is_err(),
        "the frame refuses it too"
    );
}

#[test]
fn a_partial_v1_is_rejected() {
    for member in [
        "v",
        "workspace",
        "revocation_epoch",
        "issued_at_ms",
        "peers",
        "signature",
    ] {
        let mut value = revocations_fixture();
        value["revocations"]
            .as_object_mut()
            .expect("an object")
            .remove(member);
        assert_eq!(
            parse_revocations(&value),
            Err(RevocationsError::Malformed),
            "a v1 without {member} is not partially read"
        );
    }
}

#[test]
fn a_bad_revocation_signature_is_refused() {
    // Shape is what this reader owns: whether the bytes are the console key's is the device
    // store's check, not the wire type's.
    for signature in [
        String::new(),
        "00".to_owned(),
        "22".repeat(63),
        "22".repeat(65),
        format!("{}zz", "22".repeat(63)),
        "aa".repeat(64).to_uppercase(),
    ] {
        let mut value = revocations_fixture();
        value["revocations"]["signature"] = serde_json::json!(signature);
        assert_eq!(
            parse_revocations(&value),
            Err(RevocationsError::Malformed),
            "a signature is 128 lowercase hex characters"
        );
    }
    let mut value = revocations_fixture();
    value["revocations"]["signature"] = serde_json::json!("22".repeat(64));
    assert!(
        parse_revocations(&value).is_ok(),
        "a well-shaped signature is carried for the store to verify"
    );
}

#[test]
fn an_unsorted_or_duplicate_peer_list_is_malformed() {
    let low = "11".repeat(32);
    let high = "aa".repeat(32);
    for peers in [
        serde_json::json!([high, low]),
        serde_json::json!([low, low]),
    ] {
        let mut value = revocations_fixture();
        value["revocations"]["peers"] = peers;
        assert_eq!(
            parse_revocations(&value),
            Err(RevocationsError::Malformed),
            "the list is sorted and unique, or refused"
        );
    }
}

#[test]
fn a_peer_id_that_is_not_a_key_is_malformed() {
    for bad in [
        "ab".to_owned(),
        "11".repeat(31),
        "AA".repeat(32),
        format!("{}g", "11".repeat(31)),
    ] {
        let mut value = revocations_fixture();
        value["revocations"]["peers"] = serde_json::json!([bad]);
        assert_eq!(
            parse_revocations(&value),
            Err(RevocationsError::Malformed),
            "a peer id is canonically 64 lowercase hex characters"
        );
    }
}

#[test]
fn the_peer_list_over_the_cap_is_refused_whole() {
    let mut peers: Vec<String> = (0..=MAX_REVOKED_PEERS)
        .map(|index| format!("{index:064x}"))
        .collect();
    peers.sort();
    let mut value = revocations_fixture();
    value["revocations"]["peers"] = serde_json::json!(peers);
    assert_eq!(
        parse_revocations(&value),
        Err(RevocationsError::PeerCapExceeded),
        "the snapshot is bounded and never truncated"
    );
}

#[test]
fn a_foreign_workspace_never_appears_in_a_revocation_error() {
    let foreign = "cd".repeat(16);
    let mut value = revocations_fixture();
    value["revocations"]["workspace"] = serde_json::json!(foreign);
    value["revocations"]["peers"] = serde_json::json!(["not-a-key"]);
    let error = parse_revocations(&value).expect_err("the body is refused");
    let text = error.to_string();
    assert!(
        !text.contains(&foreign),
        "a foreign workspace id never reaches an error"
    );
    assert!(
        !text.contains("not-a-key"),
        "a peer id never reaches an error"
    );
    assert!(
        !text.contains(&"22".repeat(64)),
        "the signature never reaches an error"
    );
}

#[test]
fn the_revocation_golden_fixture_bytes_are_stable() {
    let text =
        std::fs::read_to_string("tests/fixtures/revocations_v1.json").expect("the fixture reads");
    let parsed: Frame = serde_json::from_str(&text).expect("the fixture parses");
    assert_eq!(
        serde_json::to_string(&parsed).expect("serializes"),
        text.trim_end(),
        "a re-serialized fixture is byte-for-byte the committed one"
    );
}

#[test]
fn every_answer_fixture_round_trips() {
    for name in ["answer_result.json", "answer_error.json"] {
        let value = fixture(name);
        assert_eq!(round_trip::<Answer>(&value), value, "{name} round-trips");
    }
}

#[test]
fn absent_members_are_omitted_not_null() {
    let frame = Frame::call(1, serde_json::json!({ "jsonrpc": "2.0" }));
    let value = serde_json::to_value(&frame).expect("serializes");
    assert_eq!(
        value,
        serde_json::json!({ "id": 1, "mcp": { "jsonrpc": "2.0" } })
    );

    let answer = Answer {
        id: 2,
        journal_seq: None,
        body: Body::Result {
            result: serde_json::json!({ "ok": true }),
        },
    };
    let value = serde_json::to_value(&answer).expect("serializes");
    assert_eq!(
        value,
        serde_json::json!({ "id": 2, "result": { "ok": true } })
    );
}

#[test]
fn the_constructors_build_the_documented_shapes() {
    assert_eq!(
        serde_json::to_value(Frame::events(9, 41)).expect("serializes"),
        fixture("events.json")
    );
    assert_eq!(
        serde_json::to_value(Frame::unsubscribe(12, 11)).expect("serializes"),
        fixture("unsubscribe.json")
    );

    let follow = Frame::follow(
        11,
        serde_json::json!({
            "jsonrpc": "2.0", "id": 11, "method": "tools/call",
            "params": { "name": "terminal.read", "arguments": { "id": "term-1", "cursor": 1050 } }
        }),
        "term-1".to_owned(),
        1050,
    );
    assert_eq!(
        serde_json::to_value(follow).expect("serializes"),
        fixture("follow.json")
    );
}

#[test]
fn every_service_uri_fixture_round_trips() {
    let value = fixture("service_uri.json");
    let uris = value["service_uri"]
        .as_array()
        .expect("the fixture carries the accepted URIs");
    for text in uris {
        let text = text.as_str().expect("a URI is a JSON string");
        let uri: ServiceUri =
            serde_json::from_value(Value::String(text.to_owned())).expect("the URI parses");
        assert_eq!(uri.as_str(), text, "{text} is already canonical");
        assert_eq!(
            serde_json::to_value(&uri).expect("the value serializes"),
            Value::String(text.to_owned()),
            "{text} round-trips as the bare string"
        );
    }

    let refs = value["service_ref"]
        .as_array()
        .expect("the fixture carries the accepted refs");
    for expected in refs {
        let reference: ServiceRef =
            serde_json::from_value(expected.clone()).expect("the ref parses");
        assert!(reference.understood(), "{expected} is a v1 shape");
        assert_eq!(
            serde_json::to_value(&reference).expect("the value serializes"),
            *expected,
            "{expected} round-trips"
        );
    }
}

#[test]
fn an_answer_with_a_result_and_one_with_an_error_are_distinguishable() {
    let result: Answer = serde_json::from_value(fixture("answer_result.json")).expect("parses");
    assert!(matches!(result.body, Body::Result { .. }));
    let error: Answer = serde_json::from_value(fixture("answer_error.json")).expect("parses");
    assert!(matches!(error.body, Body::Error { .. }));
    assert_eq!(error.journal_seq, Some(42));
}

// ---- Enrollment v1: the inert, signed (workspace, node, peer key) credential ----

const WS: &str = "00112233445566778899aabbccddeeff";
const ID: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const TS: u64 = 1_700_000_000_000;

fn enrollment() -> EnrollmentV1 {
    EnrollmentV1::new(WS, ID, ID, 7, TS).expect("a valid v1 credential")
}

#[test]
fn enrollment_v1_round_trips_and_revalidates() {
    let value = fixture("enrollment_v1.json");
    let parsed: EnrollmentEnvelope =
        serde_json::from_value(value.clone()).expect("the envelope parses");
    assert_eq!(
        serde_json::to_value(&parsed).expect("serializes"),
        value,
        "the v1 envelope round-trips"
    );
    assert!(parsed.enrollment.understood(), "v1 is understood");

    // Serde re-applies the validation instead of trusting the wire.
    let mut corrupted = value.clone();
    corrupted["enrollment"]["workspace"] = Value::String("not-hex".to_owned());
    assert!(
        serde_json::from_value::<EnrollmentEnvelope>(corrupted).is_err(),
        "a corrupted member is refused on read"
    );
}

#[test]
fn an_unknown_version_is_refused_whole() {
    let value = fixture("enrollment_v1.json");
    let mut unknown = value.clone();
    unknown["enrollment"]["v"] = Value::from(ENROLLMENT_VERSION + 1);
    assert_eq!(
        EnrollmentEnvelope::from_value(&unknown),
        Err(EnrollmentError::UnsupportedVersion),
        "the envelope never partially reads an unknown shape"
    );
    assert_eq!(
        Enrollment::from_value(&unknown),
        Err(EnrollmentError::UnsupportedVersion),
        "the dual-read path refuses the whole value too"
    );
}

#[test]
fn uppercase_or_short_ids_are_refused() {
    let value = fixture("enrollment_v1.json");
    for (field, bad) in [
        ("workspace", "00112233445566778899AABBCCDDEEFF"),
        ("workspace", "00112233"),
        ("node", "abcdef"),
        (
            "peer_key",
            "111111111111111111111111111111111111111111111111111111111111111A",
        ),
    ] {
        let mut candidate = value.clone();
        candidate["enrollment"][field] = Value::String(bad.to_owned());
        assert_eq!(
            EnrollmentEnvelope::from_value(&candidate),
            Err(EnrollmentError::Malformed),
            "{field}={bad} is not a lowercase hex id of the right length"
        );
    }
}

#[test]
fn node_and_peer_key_must_be_one_identity() {
    let value = fixture("enrollment_v1.json");
    let mut candidate = value.clone();
    let other = format!("{}00", "f".repeat(62));
    candidate["enrollment"]["peer_key"] = Value::String(other);
    assert_eq!(
        EnrollmentEnvelope::from_value(&candidate),
        Err(EnrollmentError::NodeMismatch),
        "two names for one identity must not diverge"
    );
}

#[test]
fn the_canonical_message_changes_with_every_field() {
    let base = enrollment();
    assert_eq!(
        base.canonical_message(),
        format!("enrollment\n1\n{WS}\n{ID}\n{ID}\n7\n{TS}"),
        "one line per signed field, in order"
    );

    let different_id = "f".repeat(64);
    for (field, changed) in [
        (
            "workspace",
            EnrollmentV1::new("ffffffffffffffffffffffffffffffff", ID, ID, 7, TS),
        ),
        (
            "node/peer_key",
            EnrollmentV1::new(WS, &different_id, &different_id, 7, TS),
        ),
        ("grant_epoch", EnrollmentV1::new(WS, ID, ID, 8, TS)),
        ("issued_at_ms", EnrollmentV1::new(WS, ID, ID, 7, TS + 1)),
    ] {
        let changed = changed.expect("a valid changed credential");
        assert_ne!(
            changed.canonical_message(),
            base.canonical_message(),
            "{field} is covered by the signature"
        );
    }
}

#[test]
fn the_golden_fixture_bytes_are_stable() {
    let text =
        std::fs::read_to_string("tests/fixtures/enrollment_v1.json").expect("the fixture reads");
    let value: Value = serde_json::from_str(&text).expect("the fixture is JSON");
    let parsed: EnrollmentEnvelope =
        serde_json::from_value(value.clone()).expect("the fixture parses");
    let bytes =
        serde_json::to_string(&serde_json::to_value(&parsed).expect("a value")).expect("bytes");
    assert_eq!(
        bytes,
        text.trim(),
        "the fixture is the byte shape this build writes"
    );
}

#[test]
fn a_versionless_enrollment_reads_as_legacy_and_is_carried_unchanged() {
    let legacy = serde_json::json!({ "id": 7, "token": "srm_example" });
    let read = Enrollment::from_value(&legacy).expect("a legacy shape reads");
    assert!(matches!(read, Enrollment::Legacy(_)), "v absent is legacy");
    assert_eq!(
        serde_json::to_value(&read).expect("serializes"),
        legacy,
        "the legacy shape is not rewritten"
    );

    // The same path holds through serde, which is how a frame actually arrives.
    let through_serde: Enrollment =
        serde_json::from_value(legacy.clone()).expect("serde reads the legacy shape");
    assert!(matches!(through_serde, Enrollment::Legacy(_)));
    assert_eq!(
        serde_json::to_value(through_serde).expect("serde serializes"),
        legacy
    );
}

#[test]
fn a_non_object_enrollment_member_is_malformed_not_legacy() {
    // The member's presence is the signal: a legacy value has no `enrollment` member at all, so a
    // present one that is not an object can only be a broken v1, never a shape to carry blind.
    for bad in [
        Value::Null,
        Value::from(7),
        Value::String("legacy".to_owned()),
        Value::Array(Vec::new()),
    ] {
        let value = serde_json::json!({ "enrollment": bad, "signature": "ab".repeat(64) });
        assert_eq!(
            Enrollment::from_value(&value),
            Err(EnrollmentError::Malformed),
            "a present non-object enrollment member is malformed"
        );
    }
}

#[test]
fn a_signature_that_is_not_128_lowercase_hex_is_refused() {
    let value = fixture("enrollment_v1.json");
    let mut candidate = value.clone();
    candidate["signature"] = Value::String("ab".repeat(63));
    assert_eq!(
        EnrollmentEnvelope::from_value(&candidate),
        Err(EnrollmentError::BadSignature),
        "a short signature is refused before anything is signed"
    );
}

//! The wire's golden fixtures: each shape parses, and serializes back to the same value.
//!
//! A fixture is the contract a console and a device build against. If a field is renamed, omitted by
//! default, or made `null`, one of these fails before either side ships a wire the other cannot read.

use serde_json::Value;
use summrise_protocol::enrollment::{
    Enrollment, EnrollmentEnvelope, EnrollmentError, EnrollmentV1, ENROLLMENT_VERSION,
};
use summrise_protocol::{Answer, Body, Frame, ServiceRef, ServiceUri};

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

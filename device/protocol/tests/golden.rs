//! The wire's golden fixtures: each shape parses, and serializes back to the same value.
//!
//! A fixture is the contract a console and a device build against. If a field is renamed, omitted by
//! default, or made `null`, one of these fails before either side ships a wire the other cannot read.

use serde_json::Value;
use summrise_protocol::enrollment::{
    Enrollment, EnrollmentEnvelope, EnrollmentError, EnrollmentV1, ENROLLMENT_VERSION,
};
use summrise_protocol::revocations::{
    PeerRevocationsV1, RevocationsError, MAX_REVOKED_PEERS, REVOCATIONS_VERSION,
};
use summrise_protocol::{
    canonical_json, AssertionEnvelope, Audience, AuthorityCredential, Policy, PrincipalAssertion,
    PrincipalCredential, PrincipalWireError, ProofEnvelope, Role, ASSERTION_VERSION,
    MAX_ASSERTION_TTL_MS, MAX_CREDENTIAL_BYTES, MAX_SERVICES, PROOF_VERSION,
};
use summrise_protocol::{
    Answer, Body, ControlStateV1, Frame, Resolution, ResolveHolder, ResolveReply, ResolveRequest,
    ResolveWireError, ServiceRef, ServiceUri, CONTROL_STATE_VERSION, MAX_RESOLVE_HOLDERS,
    RESOLVE_VERSION,
};
use summrise_protocol::{
    CandidateKind, RouteCandidate, RouteError, RouteGrantEnvelope, RouteGrantV1,
    MAX_ROUTE_CANDIDATES, MAX_ROUTE_TTL_MS, ROUTE_VERSION,
};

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

// ---- Resolve v1: the inert versioned request and the bounded reply ----

/// A 64-lowercase-hex device id, as every id on this wire must be.
const RESOLVE_DEVICE: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn holder_id(n: u16) -> String {
    format!("{n:064x}")
}

fn resolve_fixture() -> Value {
    fixture("resolve_v1.json")
}

fn resolve_reply_text(resolution: &str) -> Value {
    resolve_fixture()["replies"]
        .as_array()
        .expect("the fixture carries a list of replies")
        .iter()
        .find(|reply| reply["resolution"] == resolution)
        .expect("the fixture carries this resolution")
        .clone()
}

#[test]
fn a_resolve_request_v1_round_trips_and_revalidates() {
    let value = resolve_fixture()["request"].clone();
    let parsed: ResolveRequest = serde_json::from_value(value.clone()).expect("the request parses");
    let ResolveRequest::V1(v1) = &parsed else {
        panic!("the fixture is a v1 request")
    };
    assert!(v1.understood(), "v1 is understood");
    assert!(!parsed.wrong_door(), "mcp:// is this door's scheme");
    assert_eq!(
        serde_json::to_value(&parsed).expect("serializes"),
        value,
        "the request round-trips"
    );

    // Serde re-applies the ServiceName rule instead of trusting the wire.
    let mut corrupted = value;
    corrupted["service"]["name"] = Value::String("Terminal".to_owned());
    assert!(
        serde_json::from_value::<ResolveRequest>(corrupted).is_err(),
        "an invalid name is refused on read"
    );
}

#[test]
fn an_unknown_resolve_version_is_refused_whole() {
    let mut request = resolve_fixture()["request"].clone();
    request["v"] = Value::from(RESOLVE_VERSION + 1);
    assert_eq!(
        ResolveRequest::from_value(&request),
        Err(ResolveWireError::UnsupportedVersion),
        "a request is never partially read at an unknown version"
    );

    let mut reply = resolve_reply_text("resolved");
    reply["v"] = Value::from(RESOLVE_VERSION + 1);
    assert_eq!(
        ResolveReply::from_value(&reply),
        Err(ResolveWireError::UnsupportedVersion),
        "a reply is never partially read at an unknown version"
    );
}

#[test]
fn a_partial_v1_request_is_rejected() {
    for partial in [
        serde_json::json!({ "v": 1 }),
        serde_json::json!({ "v": 1, "service": { "v": 1, "scheme": "mcp" } }),
        serde_json::json!({ "v": 1, "service": "terminal" }),
        serde_json::json!({ "v": "1", "service": { "v": 1, "scheme": "mcp", "name": "terminal" } }),
    ] {
        assert_eq!(
            ResolveRequest::from_value(&partial),
            Err(ResolveWireError::Malformed),
            "{partial} is not a complete v1 request"
        );
    }
}

#[test]
fn a_nested_service_ref_without_a_version_is_refused() {
    // A ServiceRef has no legacy spelling: it only rides inside members that are themselves new,
    // so an absent `v` is refused instead of being assumed to be v1.
    let mut request = resolve_fixture()["request"].clone();
    request["service"]
        .as_object_mut()
        .expect("an object")
        .remove("v");
    assert_eq!(
        ResolveRequest::from_value(&request),
        Err(ResolveWireError::Malformed),
        "the resolve request refuses a versionless nested ref"
    );

    let mut route = route_fixture();
    route["route_grant"]["service"]
        .as_object_mut()
        .expect("an object")
        .remove("v");
    assert_eq!(
        RouteGrantEnvelope::from_value(&route),
        Err(RouteError::Malformed),
        "the route grant refuses it the same way"
    );
}

#[test]
fn a_panel_scheme_request_is_parsed_but_flagged_wrong_door() {
    let mut value = resolve_fixture()["request"].clone();
    value["service"]["scheme"] = Value::String("panel".to_owned());
    value["service"]["name"] = Value::String(RESOLVE_DEVICE.to_owned());
    let parsed = ResolveRequest::from_value(&value).expect("panel:// is a well-formed ServiceRef");
    assert!(
        parsed.wrong_door(),
        "panel:// is the panel door's scheme, refused before any lookup"
    );
}

#[test]
fn holders_are_bounded_at_ten() {
    let eleven: Vec<ResolveHolder> = (0..=MAX_RESOLVE_HOLDERS as u16)
        .map(|n| ResolveHolder::online(&holder_id(n), None).expect("a valid holder"))
        .collect();
    let capped = ResolveReply::ambiguous(eleven).expect("a bounded ambiguous reply");
    assert_eq!(capped.holders.len(), MAX_RESOLVE_HOLDERS);
    assert!(capped.truncated, "capping says so");

    let exactly_ten: Vec<ResolveHolder> = (0..MAX_RESOLVE_HOLDERS as u16)
        .map(|n| ResolveHolder::online(&holder_id(n), None).expect("a valid holder"))
        .collect();
    let not_capped = ResolveReply::ambiguous(exactly_ten).expect("a bounded ambiguous reply");
    assert_eq!(not_capped.holders.len(), MAX_RESOLVE_HOLDERS);
    assert!(!not_capped.truncated, "ten is not more than ten");

    // A v1 writer caps, so a wire reply carrying an eleventh holder is refused whole.
    let mut over = serde_json::to_value(&capped).expect("serializes");
    let extra = over["holders"][0].clone();
    over["holders"]
        .as_array_mut()
        .expect("an array")
        .push(extra);
    assert_eq!(
        ResolveReply::from_value(&over),
        Err(ResolveWireError::Malformed),
        "a reader never holds more than the cap"
    );
}

#[test]
fn no_request_or_reply_carries_a_workspace_field() {
    let fixture = resolve_fixture();
    let request = ResolveRequest::from_value(&fixture["request"]).expect("parses");
    let reply = ResolveReply::from_value(&resolve_reply_text("resolved")).expect("parses");
    for value in [
        serde_json::to_value(&request).expect("serializes"),
        serde_json::to_value(&reply).expect("serializes"),
    ] {
        assert!(
            value.get("workspace").is_none(),
            "the caller's workspace comes from the principal, never the wire"
        );
    }

    // An extra workspace member is ignored by a v1 reader, never interpreted.
    let mut smuggled = fixture["request"].clone();
    smuggled["workspace"] = Value::String("00112233445566778899aabbccddeeff".to_owned());
    assert_eq!(
        ResolveRequest::from_value(&smuggled),
        Ok(request),
        "a workspace member changes nothing"
    );
}

#[test]
fn the_resolve_golden_fixture_bytes_are_stable() {
    let text =
        std::fs::read_to_string("tests/fixtures/resolve_v1.json").expect("the fixture reads");
    let value: Value = serde_json::from_str(&text).expect("the fixture is JSON");
    let request = serde_json::to_value(
        ResolveRequest::from_value(&value["request"]).expect("the request parses"),
    )
    .expect("serializes");
    let replies: Vec<Value> = value["replies"]
        .as_array()
        .expect("a list of replies")
        .iter()
        .map(|raw| {
            serde_json::to_value(ResolveReply::from_value(raw).expect("the reply parses"))
                .expect("serializes")
        })
        .collect();
    let rebuilt = serde_json::json!({ "replies": replies, "request": request });
    assert_eq!(
        serde_json::to_string(&rebuilt).expect("bytes"),
        text.trim(),
        "the fixture is the byte shape this build writes"
    );
}

#[test]
fn a_versionless_resolve_request_reads_as_legacy_and_is_carried_unchanged() {
    let legacy = Value::String("terminal".to_owned());
    let read = ResolveRequest::from_value(&legacy).expect("a legacy bare name reads");
    assert!(
        matches!(read, ResolveRequest::Legacy(_)),
        "v absent is the legacy bare name"
    );
    assert_eq!(
        serde_json::to_value(&read).expect("serializes"),
        legacy,
        "the legacy shape is not rewritten"
    );
    assert!(!read.wrong_door(), "the legacy path is not a door decision");

    let through_serde: ResolveRequest =
        serde_json::from_value(legacy.clone()).expect("serde reads the legacy shape");
    assert!(matches!(through_serde, ResolveRequest::Legacy(_)));
    assert_eq!(
        serde_json::to_value(through_serde).expect("serializes"),
        legacy
    );
}

#[test]
fn the_resolution_set_is_closed_and_the_not_here_kinds_collapse_to_unknown() {
    for name in [
        "out_of_scope",
        "offline",
        "cross_workspace",
        "denied",
        "Resolved",
    ] {
        assert_eq!(
            Resolution::parse(name),
            Err(ResolveWireError::Malformed),
            "{name} has no v1 spelling: a distinct answer would be an oracle"
        );
    }
    for name in ["resolved", "ambiguous", "unknown", "policy_denied"] {
        let resolution = Resolution::parse(name).expect("a v1 resolution");
        assert_eq!(resolution.as_str(), name);
    }
    assert_eq!(
        serde_json::to_value(ResolveReply::unknown()).expect("serializes"),
        serde_json::json!({ "v": 1, "resolution": "unknown", "truncated": false }),
        "nothing that is not here is named"
    );
}

#[test]
fn an_offline_holder_reads_as_unknown_not_a_candidate() {
    let mut value = resolve_reply_text("resolved");
    value["holders"][0]["online"] = Value::Bool(false);
    let reply = ResolveReply::from_value(&value).expect("a future shape parses");
    assert_eq!(
        reply.resolution,
        Resolution::Unknown,
        "a v1 reader never routes to a holder it cannot see online"
    );
    assert!(reply.holders.is_empty());
    assert!(reply.device.is_none());
}

// ---- TokenScope v1: versioned claims on the permanent-token frame member ----

use summrise_protocol::{
    TokenRole, TokenScope, TokenScopeClaims, TokenScopeError, MAX_TOKEN_SCOPE_SERVICES,
    TOKEN_SCOPE_VERSION,
};

const V1_WORKSPACE: &str = "00112233445566778899aabbccddeeff";

fn v1_scope_value() -> Value {
    fixture("token_scope.json")
}

#[test]
fn a_token_scope_without_a_version_is_the_legacy_shape() {
    let frame = fixture("call_token.json");
    let legacy = frame["token"].clone();
    let read = TokenScope::from_value(&legacy).expect("a legacy scope reads");
    assert!(read.claims.is_none(), "v absent means the legacy shape");
    assert_eq!(
        serde_json::to_value(&read).expect("serializes"),
        legacy,
        "the legacy scope is byte-for-byte unchanged"
    );

    // The same path through serde, which is how a frame actually arrives.
    let parsed: Frame = serde_json::from_value(frame.clone()).expect("the frame parses");
    assert_eq!(
        serde_json::to_value(&parsed).expect("serializes"),
        frame,
        "a legacy frame round-trips unchanged"
    );
}

#[test]
fn an_unknown_scope_version_is_refused() {
    let mut candidate = v1_scope_value();
    candidate["v"] = Value::from(TOKEN_SCOPE_VERSION + 1);
    assert_eq!(
        TokenScope::from_value(&candidate),
        Err(TokenScopeError::UnsupportedVersion),
        "an unknown version is refused whole, not partially read"
    );
    assert!(
        serde_json::from_value::<TokenScope>(candidate.clone()).is_err(),
        "serde refuses it too"
    );
    let mut frame = fixture("call_token.json");
    frame["token"] = candidate;
    assert!(
        serde_json::from_value::<Frame>(frame).is_err(),
        "the frame carrying it is refused as a whole"
    );
}

#[test]
fn token_scope_v1_claims_round_trip_and_revalidate() {
    let value = v1_scope_value();
    let parsed: TokenScope = serde_json::from_value(value.clone()).expect("the v1 scope parses");
    let claims = parsed.claims.as_ref().expect("v1 claims are carried");
    assert!(claims.understood(), "v1 is understood");
    assert_eq!(claims.v, TOKEN_SCOPE_VERSION);
    assert_eq!(claims.workspace, V1_WORKSPACE);
    assert_eq!(claims.role, TokenRole::Operator);
    assert_eq!(claims.grant_epoch, 3);
    assert_eq!(
        claims.services.as_deref(),
        Some(&["terminal".to_owned(), "files".to_owned()][..])
    );
    assert_eq!(
        serde_json::to_value(&parsed).expect("serializes"),
        value,
        "the v1 wire shape round-trips byte for byte"
    );

    let mut corrupted = value;
    corrupted["workspace"] = Value::String("not-hex".to_owned());
    assert!(
        serde_json::from_value::<TokenScope>(corrupted).is_err(),
        "a corrupted claim is refused on read"
    );
}

#[test]
fn a_v1_claim_set_is_all_or_nothing() {
    let value = v1_scope_value();
    for field in ["v", "workspace", "role", "grant_epoch"] {
        let mut candidate = value.clone();
        candidate
            .as_object_mut()
            .expect("a v1 scope is an object")
            .remove(field);
        assert_eq!(
            TokenScopeClaims::from_value(&candidate),
            Err(TokenScopeError::Malformed),
            "a partial v1 claim set is refused: {field} is missing"
        );
    }
}

#[test]
fn a_workspace_claim_is_32_lowercase_hex() {
    let value = v1_scope_value();
    for bad in [
        "00112233445566778899AABBCCDDEEFF",
        "00112233",
        "00112233445566778899aabbccddeefg",
    ] {
        let mut candidate = value.clone();
        candidate["workspace"] = Value::String(bad.to_owned());
        assert_eq!(
            TokenScopeClaims::from_value(&candidate),
            Err(TokenScopeError::Malformed),
            "{bad} is not a 32-lower-hex workspace id"
        );
    }
}

#[test]
fn a_role_claim_is_a_closed_enum() {
    let value = v1_scope_value();
    for role in ["member", "operator", "admin"] {
        let mut candidate = value.clone();
        candidate["role"] = Value::String(role.to_owned());
        assert!(
            TokenScopeClaims::from_value(&candidate).is_ok(),
            "{role} is a documented role"
        );
    }
    let mut candidate = value;
    candidate["role"] = Value::String("owner".to_owned());
    assert_eq!(
        TokenScopeClaims::from_value(&candidate),
        Err(TokenScopeError::Malformed),
        "an undocumented role is refused"
    );
}

#[test]
fn an_epoch_claim_must_be_a_positive_number() {
    let value = v1_scope_value();
    let mut valid = value.clone();
    valid["grant_epoch"] = Value::from(1);
    assert!(
        TokenScopeClaims::from_value(&valid).is_ok(),
        "epoch one is valid"
    );
    for bad in [
        Value::from(0),
        Value::String("3".to_owned()),
        Value::from(-1),
    ] {
        let mut candidate = value.clone();
        candidate["grant_epoch"] = bad.clone();
        assert_eq!(
            TokenScopeClaims::from_value(&candidate),
            Err(TokenScopeError::Malformed),
            "{bad} is not a positive epoch"
        );
    }
}

#[test]
fn a_services_claim_is_bounded_deduped_and_valid() {
    let base = v1_scope_value();

    let mut absent = base.clone();
    absent
        .as_object_mut()
        .expect("a v1 scope is an object")
        .remove("services");
    let claims = TokenScopeClaims::from_value(&absent).expect("services are optional");
    assert!(
        claims.services.is_none(),
        "absence means no service narrowing"
    );

    let mut full = base.clone();
    full["services"] = Value::Array(
        (0..MAX_TOKEN_SCOPE_SERVICES)
            .map(|i| Value::String(format!("svc-{i}")))
            .collect(),
    );
    assert!(
        TokenScopeClaims::from_value(&full).is_ok(),
        "the service ceiling is admitted"
    );
    let mut too_many = base.clone();
    too_many["services"] = Value::Array(
        (0..=MAX_TOKEN_SCOPE_SERVICES)
            .map(|i| Value::String(format!("svc-{i}")))
            .collect(),
    );
    assert_eq!(
        TokenScopeClaims::from_value(&too_many),
        Err(TokenScopeError::Malformed),
        "one name past the ceiling is refused"
    );

    let mut invalid = base.clone();
    invalid["services"] = serde_json::json!(["Bad Name"]);
    assert_eq!(
        TokenScopeClaims::from_value(&invalid),
        Err(TokenScopeError::Malformed),
        "a service name must follow the A3 name rule"
    );
    let mut duplicate = base;
    duplicate["services"] = serde_json::json!(["terminal", "terminal"]);
    assert_eq!(
        TokenScopeClaims::from_value(&duplicate),
        Err(TokenScopeError::Malformed),
        "the services claim is a set, not a list with duplicates"
    );
}

#[test]
fn a_null_services_claim_is_malformed_like_a_principal_assertion() {
    // Optional members are omitted, never written as null. The legacy `expires_at_ms` keeps its
    // documented null-means-absent read, but the new `services` claim does not inherit it: a
    // PrincipalAssertion already refuses null, and the two shapes agree.
    let mut value = v1_scope_value();
    value["services"] = Value::Null;
    assert_eq!(
        TokenScopeClaims::from_value(&value),
        Err(TokenScopeError::Malformed),
        "a null services claim is not an absent one"
    );

    let mut legacy = fixture("call_token.json")["token"].clone();
    legacy["expires_at_ms"] = Value::Null;
    assert!(
        TokenScope::from_value(&legacy).is_ok(),
        "the legacy member keeps its documented null-as-absent read"
    );
}

#[test]
fn the_golden_token_scope_fixture_bytes_are_stable() {
    let text =
        std::fs::read_to_string("tests/fixtures/token_scope.json").expect("the fixture reads");
    let value: Value = serde_json::from_str(&text).expect("the fixture is JSON");
    let parsed: TokenScope =
        serde_json::from_value(value.clone()).expect("the fixture parses as v1");
    let bytes = serde_json::to_string(&parsed).expect("bytes");
    assert_eq!(
        bytes,
        text.trim(),
        "the fixture is the byte shape this build writes"
    );
}

// ---- PrincipalAssertion v1 / HolderProof v1: the inert portable identity ----

const ASSERT_WORKSPACE: &str = "00112233445566778899aabbccddeeff";
const ASSERT_PRINCIPAL: &str = "22222222222222222222222222222222";
const ASSERT_HOLDER: &str = "abababababababababababababababababababababababababababababababab";
const ASSERT_NONCE: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";
const ASSERT_DEVICE: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn assertion_fixture() -> Value {
    fixture("principal_assertion_v1.json")
}

fn proof_fixture() -> Value {
    fixture("holder_proof_v1.json")
}

fn assertion_from(value: &Value) -> PrincipalAssertion {
    AssertionEnvelope::from_value(value)
        .expect("a valid assertion envelope")
        .assertion
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn assertion_with(edit: impl FnOnce(&mut Value)) -> PrincipalAssertion {
    let mut value = assertion_fixture();
    edit(&mut value["assertion"]);
    assertion_from(&value)
}

#[test]
fn assertion_v1_round_trips_and_revalidates() {
    let value = assertion_fixture();
    let parsed: AssertionEnvelope =
        serde_json::from_value(value.clone()).expect("the assertion envelope parses");
    assert_eq!(parsed.assertion.v, ASSERTION_VERSION, "the fixture is v1");
    assert!(parsed.assertion.understood(), "v1 is understood");
    assert_eq!(
        serde_json::to_value(&parsed).expect("serializes"),
        value,
        "the assertion envelope round-trips"
    );

    // Serde re-applies every rule instead of trusting the wire.
    for (field, bad) in [
        ("workspace", Value::String("not-hex".to_owned())),
        ("role", Value::String("owner".to_owned())),
        ("grant_epoch", Value::from(0)),
        ("expires_at_ms", Value::from(1_000)),
    ] {
        let mut corrupted = value.clone();
        corrupted["assertion"][field] = bad;
        assert!(
            serde_json::from_value::<AssertionEnvelope>(corrupted).is_err(),
            "{field} is validated on read"
        );
    }

    // The credential carries both envelopes and is checked whole.
    let credential_value = serde_json::json!({
        "assertion": assertion_fixture(),
        "proof": proof_fixture(),
    });
    let credential: PrincipalCredential =
        serde_json::from_value(credential_value.clone()).expect("the credential parses");
    assert_eq!(
        serde_json::to_value(&credential).expect("serializes"),
        credential_value,
        "the credential round-trips"
    );
}

#[test]
fn an_unknown_assertion_version_is_refused_whole() {
    let mut unknown = assertion_fixture();
    unknown["assertion"]["v"] = Value::from(ASSERTION_VERSION + 1);
    assert_eq!(
        AssertionEnvelope::from_value(&unknown),
        Err(PrincipalWireError::UnsupportedVersion),
        "an unknown assertion version is refused whole, never partially read"
    );

    // Inside a present `principal` member, an absent `v` is not the legacy shape.
    let mut absent = assertion_fixture();
    absent["assertion"]
        .as_object_mut()
        .expect("an object")
        .remove("v");
    assert_eq!(
        AssertionEnvelope::from_value(&absent),
        Err(PrincipalWireError::UnsupportedVersion),
        "a missing version inside a present member is not legacy"
    );

    let mut unknown_proof = proof_fixture();
    unknown_proof["proof"]["v"] = Value::from(PROOF_VERSION + 1);
    assert_eq!(
        ProofEnvelope::from_value(&unknown_proof),
        Err(PrincipalWireError::UnsupportedVersion),
        "an unknown proof version is refused whole"
    );

    let mut credential = serde_json::json!({
        "assertion": assertion_fixture(),
        "proof": proof_fixture(),
    });
    credential["proof"]["proof"]["v"] = Value::from(PROOF_VERSION + 1);
    assert_eq!(
        PrincipalCredential::from_value(&credential),
        Err(PrincipalWireError::UnsupportedVersion),
        "the credential refuses the whole value when one half is unknown"
    );
}

#[test]
fn uppercase_or_short_assertion_ids_are_refused() {
    for (field, bad) in [
        ("workspace", "00112233445566778899AABBCCDDEEFF".to_owned()),
        ("workspace", "00112233".to_owned()),
        ("principal", "2222".to_owned()),
        (
            "holder",
            "ABABABABABABABABABABABABABABABABABABABABABABABABABABABABABABABAB".to_owned(),
        ),
        ("nonce", "cdcd".to_owned()),
    ] {
        let mut candidate = assertion_fixture();
        candidate["assertion"][field] = Value::String(bad.clone());
        assert_eq!(
            AssertionEnvelope::from_value(&candidate),
            Err(PrincipalWireError::Malformed),
            "{field}={bad} is not a lowercase hex id of the right length"
        );
    }

    for (field, bad) in [
        ("assertion_hash", "ef".to_owned()),
        ("nonce", "34".to_owned()),
        ("request_hash", "56".repeat(31)),
        ("target", format!("mcp:{}", "0".repeat(63))),
    ] {
        let mut candidate = proof_fixture();
        candidate["proof"][field] = Value::String(bad.clone());
        assert_eq!(
            ProofEnvelope::from_value(&candidate),
            Err(PrincipalWireError::Malformed),
            "{field}={bad} is not the shape this wire carries"
        );
    }

    let mut bad_signature = assertion_fixture();
    bad_signature["signature"] = Value::String("ab".repeat(63));
    assert_eq!(
        AssertionEnvelope::from_value(&bad_signature),
        Err(PrincipalWireError::BadSignature),
        "a short signature is refused before anything is signed"
    );
}

#[test]
fn services_are_validated_deduped_and_never_empty_when_present() {
    for (why, services) in [
        ("an empty list is not a narrowing", serde_json::json!([])),
        (
            "a duplicate is refused, never silently deduped into a different message",
            serde_json::json!(["files.read", "files.read"]),
        ),
        (
            "an invalid service name is refused",
            serde_json::json!(["Files.Read"]),
        ),
        (
            "more than the cap is refused",
            Value::Array(
                (0..=MAX_SERVICES)
                    .map(|n| Value::String(format!("svc{n}")))
                    .collect(),
            ),
        ),
    ] {
        let mut candidate = assertion_fixture();
        candidate["assertion"]["services"] = services;
        assert_eq!(
            AssertionEnvelope::from_value(&candidate),
            Err(PrincipalWireError::Malformed),
            "{why}"
        );
    }

    // Absent is allowed, and it is omitted - never null.
    let mut absent = assertion_fixture();
    absent["assertion"]
        .as_object_mut()
        .expect("an object")
        .remove("services");
    let parsed = AssertionEnvelope::from_value(&absent).expect("absent services are allowed");
    assert!(parsed.assertion.services.is_none());
    assert!(
        serde_json::to_value(&parsed)
            .expect("serializes")
            .get("services")
            .is_none(),
        "an absent member is omitted, never null"
    );

    // Exactly the cap is accepted.
    let mut capped = assertion_fixture();
    capped["assertion"]["services"] = Value::Array(
        (0..MAX_SERVICES)
            .map(|n| Value::String(format!("svc{n}")))
            .collect(),
    );
    let parsed = AssertionEnvelope::from_value(&capped).expect("the cap is accepted");
    assert_eq!(
        parsed.assertion.services.expect("present").len(),
        MAX_SERVICES
    );
}

#[test]
fn an_unknown_audience_or_policy_is_refused() {
    for bad in [
        "workspace2",
        "workspace:",
        "device:",
        "device:xyz",
        "service:",
        "service:Bad.Name",
        "Service:files",
        "mcp:files",
    ] {
        let mut candidate = assertion_fixture();
        candidate["assertion"]["audience"] = Value::String(bad.to_owned());
        assert_eq!(
            AssertionEnvelope::from_value(&candidate),
            Err(PrincipalWireError::Malformed),
            "{bad} is not a v1 audience"
        );
    }

    for bad in ["loose", "Open", ""] {
        let mut candidate = assertion_fixture();
        candidate["assertion"]["policy"] = Value::String(bad.to_owned());
        assert_eq!(
            AssertionEnvelope::from_value(&candidate),
            Err(PrincipalWireError::Malformed),
            "{bad} is not a v1 policy"
        );
    }

    for text in ["workspace", "service:files.read"] {
        let audience = Audience::parse(text).expect("a v1 audience");
        assert_eq!(audience.as_str(), text);
    }
    let device = format!("device:{ASSERT_DEVICE}");
    assert_eq!(
        Audience::parse(&device)
            .expect("a device audience")
            .as_str(),
        device
    );

    // The closed sets: a known spelling parses, anything else does not.
    for (role, expected) in [
        ("member", Role::Member),
        ("operator", Role::Operator),
        ("admin", Role::Admin),
    ] {
        assert_eq!(Role::parse(role), Ok(expected));
        assert_eq!(expected.as_str(), role);
    }
    assert_eq!(Role::parse("owner"), Err(PrincipalWireError::Malformed));
    for (policy, expected) in [("open", Policy::Open), ("strict", Policy::Strict)] {
        assert_eq!(Policy::parse(policy), Ok(expected));
        assert_eq!(expected.as_str(), policy);
    }
    assert_eq!(Policy::parse("loose"), Err(PrincipalWireError::Malformed));
}

#[test]
fn the_assertion_canonical_message_changes_with_every_field() {
    let base = assertion_from(&assertion_fixture());
    assert_eq!(
        base.canonical_message(),
        format!(
            "principal-assertion\n1\n{ASSERT_WORKSPACE}\n{ASSERT_PRINCIPAL}\noperator\n\
             files.read,terminal.create\n7\n1700000000000\n1700000900000\ndevice:{ASSERT_DEVICE}\n\
             open\n{ASSERT_HOLDER}\nfalse\n{ASSERT_NONCE}"
        ),
        "one line per signed field, in order"
    );

    let changed: Vec<(&str, PrincipalAssertion)> = vec![
        (
            "workspace",
            assertion_with(|a| a["workspace"] = Value::String("f".repeat(32))),
        ),
        (
            "principal",
            assertion_with(|a| a["principal"] = Value::String("3".repeat(32))),
        ),
        (
            "role",
            assertion_with(|a| a["role"] = Value::String("admin".to_owned())),
        ),
        (
            "services",
            assertion_with(|a| a["services"] = serde_json::json!(["files.read"])),
        ),
        (
            "services-absent",
            assertion_with(|a| {
                a.as_object_mut().expect("an object").remove("services");
            }),
        ),
        (
            "grant_epoch",
            assertion_with(|a| a["grant_epoch"] = Value::from(8)),
        ),
        (
            "issued_at_ms",
            assertion_with(|a| a["issued_at_ms"] = Value::from(1_700_000_000_001u64)),
        ),
        (
            "expires_at_ms",
            assertion_with(|a| a["expires_at_ms"] = Value::from(1_700_000_900_001u64)),
        ),
        (
            "audience",
            assertion_with(|a| a["audience"] = Value::String("workspace".to_owned())),
        ),
        (
            "policy",
            assertion_with(|a| a["policy"] = Value::String("strict".to_owned())),
        ),
        (
            "holder",
            assertion_with(|a| a["holder"] = Value::String("ef".repeat(32))),
        ),
        (
            "allow_destructive",
            assertion_with(|a| a["allow_destructive"] = Value::Bool(true)),
        ),
        (
            "nonce",
            assertion_with(|a| a["nonce"] = Value::String("12".repeat(16))),
        ),
    ];
    for (field, changed) in changed {
        assert_ne!(
            changed.canonical_message(),
            base.canonical_message(),
            "{field} is covered by the signature"
        );
    }

    // The TTL bound is a wire rule, not a policy the reader may skip.
    let mut long = assertion_fixture();
    long["assertion"]["expires_at_ms"] =
        Value::from(1_700_000_000_000u64 + MAX_ASSERTION_TTL_MS + 1);
    assert_eq!(
        AssertionEnvelope::from_value(&long),
        Err(PrincipalWireError::Malformed),
        "a credential longer than the maximum TTL is refused on read"
    );
}

#[test]
fn a_reordered_or_trailing_field_is_not_the_same_message() {
    // Member order on the wire is not the message: the reader parses claims, and the canonical
    // message is rebuilt from the struct in one fixed order.
    let value = assertion_fixture();
    let mut reversed = serde_json::Map::new();
    for (key, member) in value["assertion"]
        .as_object()
        .expect("an object")
        .iter()
        .rev()
    {
        reversed.insert(key.clone(), member.clone());
    }
    let mut reordered = value.clone();
    reordered["assertion"] = Value::Object(reversed);
    assert_eq!(
        assertion_from(&reordered).canonical_message(),
        assertion_from(&value).canonical_message(),
        "JSON member order is not part of the claim"
    );

    // Moving a value across a field boundary is a different message, even when both values have
    // the same shape.
    let mut swapped = value.clone();
    swapped["assertion"]["workspace"] = value["assertion"]["principal"].clone();
    swapped["assertion"]["principal"] = value["assertion"]["workspace"].clone();
    assert_ne!(
        assertion_from(&swapped).canonical_message(),
        assertion_from(&value).canonical_message(),
        "fields are positional: the same bytes in another field are another claim"
    );

    // There is no trailing tolerance and no trimming: the signed message is exact bytes.
    let message = assertion_from(&value).canonical_message();
    assert!(!message.ends_with('\n'), "no trailing newline is written");
    assert_ne!(
        format!("{message}\n"),
        message,
        "a trailing line is not the same message"
    );
    assert_ne!(
        message.trim_end(),
        format!("{message}\n"),
        "trimming cannot recover an appended line"
    );

    // The services line is written even when absent, so dropping it changes the message.
    let mut absent = value.clone();
    absent["assertion"]
        .as_object_mut()
        .expect("an object")
        .remove("services");
    let absent_message = assertion_from(&absent).canonical_message();
    assert!(
        absent_message.contains("\noperator\n\n7\n"),
        "an absent services claim is an empty line, not a missing one"
    );
    assert_ne!(absent_message, message);
    let dropped = absent_message.replacen("\n\n", "\n", 1);
    assert_ne!(
        dropped, absent_message,
        "the empty line is part of the signed bytes"
    );
}

#[test]
fn canonical_json_sorts_keys_and_matches_the_golden_vectors() {
    let vectors = fixture("canonical_json.json");
    for vector in vectors["vectors"].as_array().expect("a list of vectors") {
        assert_eq!(
            canonical_json(vector["value"].clone()),
            vector["canonical"].as_str().expect("a canonical string"),
            "{} canonicalizes as pinned",
            vector["value"]
        );
    }

    // Two spellings of one value are one canonical string.
    assert_eq!(
        canonical_json(serde_json::json!({ "b": 1, "a": { "d": 2, "c": 3 } })),
        canonical_json(serde_json::json!({ "a": { "c": 3, "d": 2 }, "b": 1 })),
        "canonical JSON ignores the input's member order"
    );
    assert_eq!(
        canonical_json(serde_json::json!({ "a": [1, 2], "b": "x y" })),
        r#"{"a":[1,2],"b":"x y"}"#,
        "no whitespace survives"
    );
    // Arrays are ordered data, not sets.
    assert_ne!(
        canonical_json(serde_json::json!([1, 2])),
        canonical_json(serde_json::json!([2, 1])),
        "array order is significant"
    );
}

#[test]
fn the_principal_golden_fixture_bytes_are_stable() {
    let assertion_text =
        std::fs::read_to_string("tests/fixtures/principal_assertion_v1.json").expect("reads");
    let assertion_value: Value = serde_json::from_str(&assertion_text).expect("JSON");
    let assertion = AssertionEnvelope::from_value(&assertion_value).expect("parses");
    assert_eq!(
        serde_json::to_string(&serde_json::to_value(&assertion).expect("a value")).expect("bytes"),
        assertion_text.trim(),
        "the assertion fixture is the byte shape this build writes"
    );

    let proof_text = std::fs::read_to_string("tests/fixtures/holder_proof_v1.json").expect("reads");
    let proof_value: Value = serde_json::from_str(&proof_text).expect("JSON");
    let proof = ProofEnvelope::from_value(&proof_value).expect("parses");
    assert_eq!(
        serde_json::to_string(&serde_json::to_value(&proof).expect("a value")).expect("bytes"),
        proof_text.trim(),
        "the proof fixture is the byte shape this build writes"
    );

    let json_text = std::fs::read_to_string("tests/fixtures/canonical_json.json").expect("reads");
    let json_value: Value = serde_json::from_str(&json_text).expect("JSON");
    let rebuilt = serde_json::json!({
        "vectors": json_value["vectors"]
            .as_array()
            .expect("a list")
            .iter()
            .map(|vector| serde_json::json!({
                "canonical": canonical_json(vector["value"].clone()),
                "value": vector["value"].clone(),
            }))
            .collect::<Vec<_>>(),
    });
    assert_eq!(
        serde_json::to_string(&rebuilt).expect("bytes"),
        json_text.trim(),
        "the canonical-JSON fixture is the byte shape this build writes"
    );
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

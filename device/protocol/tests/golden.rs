//! The wire's golden fixtures: each shape parses, and serializes back to the same value.
//!
//! A fixture is the contract a console and a device build against. If a field is renamed, omitted by
//! default, or made `null`, one of these fails before either side ships a wire the other cannot read.

use serde_json::Value;
use summrise_protocol::enrollment::{
    Enrollment, EnrollmentEnvelope, EnrollmentError, EnrollmentV1, ENROLLMENT_VERSION,
};
use summrise_protocol::{
    Answer, Body, Frame, Resolution, ResolveHolder, ResolveReply, ResolveRequest, ResolveWireError,
    ServiceRef, ServiceUri, MAX_RESOLVE_HOLDERS, RESOLVE_VERSION,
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

//! PrincipalAssertion v1 / HolderProof v1: the inert portable identity.
//!
//! The fourth cluster carved out of `tests/golden.rs`; the assertions are verbatim. The helpers
//! the remaining holder-proof tests still call stay here as `pub(super)` and the root re-uses them.

use serde_json::Value;
use summrise_protocol::{
    canonical_json, AssertionEnvelope, Audience, Policy, PrincipalAssertion, PrincipalCredential,
    PrincipalWireError, ProofEnvelope, Role, ASSERTION_VERSION, MAX_ASSERTION_TTL_MS, MAX_SERVICES,
    PROOF_VERSION,
};

use super::fixture;

// ---- PrincipalAssertion v1 / HolderProof v1: the inert portable identity ----

const ASSERT_WORKSPACE: &str = "00112233445566778899aabbccddeeff";
const ASSERT_PRINCIPAL: &str = "22222222222222222222222222222222";
const ASSERT_HOLDER: &str = "abababababababababababababababababababababababababababababababab";
const ASSERT_NONCE: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";
pub(super) const ASSERT_DEVICE: &str =
    "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

pub(super) fn assertion_fixture() -> Value {
    fixture("principal_assertion_v1.json")
}

pub(super) fn proof_fixture() -> Value {
    fixture("holder_proof_v1.json")
}

pub(super) fn assertion_from(value: &Value) -> PrincipalAssertion {
    AssertionEnvelope::from_value(value)
        .expect("a valid assertion envelope")
        .assertion
}

pub(super) fn hex(bytes: &[u8]) -> String {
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

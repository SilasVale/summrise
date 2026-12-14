//! TokenScope v1: versioned claims on the permanent-token frame member.
//!
//! The third cluster carved out of `tests/golden.rs`; the assertions are verbatim.

use serde_json::Value;
use summrise_protocol::Frame;

use super::fixture;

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

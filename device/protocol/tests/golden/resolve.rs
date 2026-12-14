//! Resolve v1: the inert versioned request and the bounded reply.
//!
//! The second cluster carved out of `tests/golden.rs`; the assertions are verbatim.

use serde_json::Value;
use summrise_protocol::{
    Resolution, ResolveHolder, ResolveReply, ResolveRequest, ResolveWireError, RouteError,
    RouteGrantEnvelope, MAX_RESOLVE_HOLDERS, RESOLVE_VERSION,
};

use super::fixture;
use super::route_grant::route_fixture;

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

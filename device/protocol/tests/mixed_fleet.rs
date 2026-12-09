//! Mixed-fleet wire replay: what a **2.0.47 device reader** does with what this build writes.
//!
//! The fleet is not one version. A 2.0.47 device (the binary on 9VH and 84T when the P3 shapes
//! landed) reads the console's frames with the structs it was built with. The migration matrix
//! (`round18/p3-6-migration-matrix.md` §0 item 5, gap G8) could only say "the old reader ignores
//! an unknown member" by reading serde derives; this file executes it.
//!
//! The readers below are **mirrors of `v2.0.47` (tag, commit 197d6de4)**, not this build's
//! types, kept member for member and without `deny_unknown_fields` (the old source has none):
//!
//! - `DeviceFrame2047`: `device/protocol/src/lib.rs:18-42` at 2.0.47 (seven members: no
//!   `principal`, no `control`).
//! - `TokenScope2047`: `device/protocol/src/lib.rs:129-141` at 2.0.47 (five members, no claims).
//! - `EnrollmentFile2047` + `admit_2047`: `device/device/src/console.rs:276-300` and
//!   `device/device/src/remote.rs:148-180` at 2.0.47 (the `{id, token}` file reader, and the
//!   `NoGrant` refusal when a frame carries neither a token nor a grant).
//!
//! A mirror can drift; the comment on each type names the release it was copied from. The point is
//! not to run the old binary (it is not in this repo) but to make the compatibility claim an
//! assertion: the old reader must accept every shape this build can write, and the one shape it
//! cannot serve must be named here instead of discovered in the field.

use serde::Deserialize;
use serde_json::{json, Value};
use summrise_protocol::{ControlStateV1, Frame, TokenScope};

fn fixture(name: &str) -> Value {
    let text =
        std::fs::read_to_string(format!("tests/fixtures/{name}")).expect("the fixture reads");
    serde_json::from_str(&text).expect("the fixture is JSON")
}

/// `Frame` as `v2.0.47` (197d6de4) declared it, member for member.
#[derive(Debug, Deserialize)]
#[allow(dead_code)] // a mirror keeps every member the old reader had
struct DeviceFrame2047 {
    id: u64,
    mcp: Option<Value>,
    subscribe: Option<Value>,
    events: Option<Value>,
    unsubscribe: Option<Value>,
    grant: Option<Value>,
    token: Option<TokenScope2047>,
    trace: Option<String>,
}

/// `TokenScope` as `v2.0.47` declared it: the legacy members only.
#[derive(Debug, Deserialize)]
#[allow(dead_code)] // a mirror keeps every member the old reader had
struct TokenScope2047 {
    token_id: String,
    device_id: String,
    scopes: Vec<String>,
    allow_destructive: bool,
    expires_at_ms: Option<u64>,
}

/// The registration-response reader `parse_enrollment` used at 2.0.47: `{id, token}` and nothing
/// else, so every other member of the answer is ignored.
#[derive(Debug, Deserialize)]
struct EnrollmentFile2047 {
    id: String,
    token: String,
}

/// The one refusal a 2.0.47 device reaches for a frame with no token and no grant.
#[derive(Debug, PartialEq, Eq)]
enum Refusal2047 {
    NoGrant,
}

/// `remote::admit`'s first decision at 2.0.47: a token is admitted, else a grant is required, else
/// `NoGrant`. Later checks (device id, expiry, tool coverage) are irrelevant to a frame that
/// carries neither authority.
fn admit_2047(frame: &DeviceFrame2047) -> Result<(), Refusal2047> {
    if frame.token.is_some() || frame.grant.is_some() {
        return Ok(());
    }
    Err(Refusal2047::NoGrant)
}

fn old_frame(value: &Value) -> DeviceFrame2047 {
    serde_json::from_value(value.clone()).expect("the 2.0.47 reader accepts the frame")
}

#[test]
fn an_old_device_reads_a_v1_token_scope_as_the_legacy_scope() {
    // The console's token frame, with the v1 claim set this build can read and write.
    let mut frame = fixture("call_token.json");
    frame["token"] = fixture("token_scope.json");

    let old = old_frame(&frame);
    let scope = old
        .token
        .as_ref()
        .expect("the old reader keeps the token member");
    let written: TokenScope =
        serde_json::from_value(frame["token"].clone()).expect("this build reads its own v1 scope");
    assert!(written.claims.is_some(), "the fixture is the v1 shape");
    assert_eq!(scope.token_id, written.token_id);
    assert_eq!(scope.device_id, written.device_id);
    assert_eq!(scope.scopes, written.scopes);
    assert_eq!(scope.allow_destructive, written.allow_destructive);
    assert_eq!(scope.expires_at_ms, written.expires_at_ms);
    assert_eq!(
        admit_2047(&old),
        Ok(()),
        "the old device admits on the legacy members exactly as before"
    );
}

#[test]
fn an_old_device_ignores_the_control_member_and_refuses_the_frame_as_a_call() {
    // `control_state_v1.json` is a control-only frame: id plus the control member.
    let old = old_frame(&fixture("control_state_v1.json"));
    assert!(old.mcp.is_none(), "a control frame carries no call");
    assert!(old.token.is_none() && old.grant.is_none());
    assert_eq!(
        admit_2047(&old),
        Err(Refusal2047::NoGrant),
        "2.0.47 has no control branch: it reaches admit and refuses NoGrant, then audits the \
         refusal and answers an error"
    );

    // That is why the console may send a control frame only to a device that advertised the
    // feature (`channels.rs` `supports_control`; proven by
    // `an_old_device_without_the_feature_gets_no_control_frame`). An old device's status frame
    // has no `features` member at all, so the gate reads it as absent.
}

#[test]
fn a_control_frame_with_an_unknown_member_is_still_v1() {
    let mut body = fixture("control_state_v1.json")["control"].clone();
    let known: ControlStateV1 = serde_json::from_value(body.clone()).expect("valid v1");
    body["future_member"] = json!({ "a_new_claim": 7 });

    let read: ControlStateV1 =
        serde_json::from_value(body).expect("an unknown member is additive, not a refusal");
    assert_eq!(
        read.canonical_message(),
        known.canonical_message(),
        "the signature covers the known fields only, so an unknown member cannot change it"
    );
}

#[test]
fn a_control_frame_without_an_epoch_is_refused_whole() {
    let mut frame = fixture("control_state_v1.json");
    frame["control"]
        .as_object_mut()
        .expect("the control body is an object")
        .remove("grant_epoch");

    assert!(
        serde_json::from_value::<ControlStateV1>(frame["control"].clone()).is_err(),
        "a partial v1 body is malformed, never decoded with a default epoch"
    );
    assert!(
        serde_json::from_value::<Frame>(frame).is_err(),
        "the frame is refused whole, so no pin path sees an absent epoch"
    );
}

#[test]
fn an_old_device_reads_the_registration_response_carrying_a_credential() {
    let id = "11".repeat(32);
    let token = "ab".repeat(32);
    // The answer `RegisterResponse` writes: the flattened device, the token, and the flag-gated
    // enrollment envelope.
    let response = json!({
        "id": id,
        "public_key": id,
        "registered_at_ms": 1,
        "last_seen_ms": 1,
        "token": token,
        "enrollment": fixture("enrollment_v1.json"),
    });

    let old: EnrollmentFile2047 =
        serde_json::from_value(response).expect("the 2.0.47 {id, token} reader accepts the answer");
    assert_eq!(old.id, id);
    assert_eq!(old.token, token);
}

#[test]
fn a_frame_without_a_token_scope_reads_as_no_token() {
    let mut frame =
        serde_json::to_value(Frame::call(1, json!({ "jsonrpc": "2.0" }))).expect("serializes");
    assert!(frame.get("token").is_none(), "absent, never null");
    frame["grant"] = json!({
        "grant": {
            "device_id": "ab",
            "tools": [],
            "expires_at_ms": 1,
            "allow_destructive": false,
            "nonce": "",
            "grant_epoch": 0
        },
        "signature": "cd"
    });
    let old = old_frame(&frame);
    assert!(old.token.is_none());
    assert_eq!(
        admit_2047(&old),
        Ok(()),
        "a grant frame still takes its grant branch"
    );

    // And a token scope without `v` is the legacy shape this build dual-reads.
    let legacy = fixture("call_token.json")["token"].clone();
    let read = TokenScope::from_value(&legacy).expect("a legacy scope reads");
    assert!(read.claims.is_none());
}

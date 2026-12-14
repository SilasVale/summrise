//! The protocol crate's unit tests: the entry call, reply, stream frames and fixture helpers the
//! entry, frame and answer modules also read from.
//!
//! Moved verbatim out of `lib.rs`; the assertions are unchanged.

use super::*;
use serde_json::{json, Value};

#[test]
fn an_entry_reply_names_one_code_and_never_echoes_a_credential() {
    let refused = EntryReply::refused("bad_credential");
    let text = serde_json::to_value(&refused).expect("the reply serializes");
    assert_eq!(text["ok"], false);
    assert_eq!(text["body"]["error"], "bad_credential");
    let read: EntryReply = serde_json::from_value(text).expect("the reply reads");
    assert_eq!(read, refused);

    let ok = EntryReply::ok(json!({"assertion": "x"}));
    assert!(ok.ok);
}

fn entry_http_fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../device/tests/fixtures/entry/entry-http-v1.json"
    ))
    .expect("the http entry fixture parses")
}

pub(super) fn valid_http_body() -> Value {
    entry_http_fixture()["request"]["body"].clone()
}

#[test]
fn entry_http_v1_round_trips_and_refuses_an_unknown_schema() {
    let fixture = entry_http_fixture();
    let frame_id = fixture["frame_id"].as_u64().expect("frame id is a number");
    assert_eq!(frame_id, 7);

    let call: EntryCall =
        serde_json::from_value(fixture["request"].clone()).expect("the fixture request reads");
    assert_eq!(call.validate(), Ok(()));
    assert_eq!(
        serde_json::to_value(&call).expect("the call serializes"),
        fixture["request"]
    );

    let reply: EntryReply =
        serde_json::from_value(fixture["reply"].clone()).expect("the fixture reply reads");
    assert_eq!(
        serde_json::to_value(&reply).expect("the reply serializes"),
        fixture["reply"]
    );

    let frame = Frame::entry(frame_id, call);
    let text = serde_json::to_value(&frame).expect("the frame serializes");
    assert_eq!(text["id"], 7);
    assert_eq!(text["entry"]["op"], "http.request");

    let refused: EntryCall =
        serde_json::from_value(fixture["refuses_unknown_schema"]["request"].clone())
            .expect("the unknown-schema request reads");
    assert_eq!(refused.validate(), Err(EntryCallError::Malformed));

    let mut unknown = refused;
    unknown.body = valid_http_body();
    unknown.op = "http.unknown".to_owned();
    assert_eq!(unknown.validate(), Err(EntryCallError::UnknownOp));
}

fn entry_route_fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../device/tests/fixtures/entry/entry-route-v1.json"
    ))
    .expect("the route entry fixture parses")
}

pub(super) fn valid_route_body() -> Value {
    entry_route_fixture()["request"]["body"].clone()
}

#[test]
fn entry_route_v1_round_trips_and_refuses_an_unknown_schema() {
    let fixture = entry_route_fixture();
    let frame_id = fixture["frame_id"].as_u64().expect("frame id is a number");
    assert_eq!(frame_id, 7);

    let call: EntryCall =
        serde_json::from_value(fixture["request"].clone()).expect("the fixture request reads");
    assert_eq!(call.validate(), Ok(()));
    assert_eq!(
        serde_json::to_value(&call).expect("the call serializes"),
        fixture["request"]
    );

    let reply: EntryReply =
        serde_json::from_value(fixture["reply"].clone()).expect("the fixture reply reads");
    assert_eq!(
        serde_json::to_value(&reply).expect("the reply serializes"),
        fixture["reply"]
    );

    let frame = Frame::entry(frame_id, call);
    let text = serde_json::to_value(&frame).expect("the frame serializes");
    assert_eq!(text["id"], 7);
    assert_eq!(text["entry"]["op"], "route.grant");

    let refused: EntryCall =
        serde_json::from_value(fixture["refuses_unknown_schema"]["request"].clone())
            .expect("the unknown-schema request reads");
    assert_eq!(refused.validate(), Err(EntryCallError::Malformed));

    let mut unknown = EntryCall::new(ENTRY_OP_ROUTE_GRANT, valid_route_body());
    unknown.op = fixture["refuses_unknown_op"]["op"]
        .as_str()
        .expect("unknown op is a string")
        .to_owned();
    assert_eq!(unknown.validate(), Err(EntryCallError::UnknownOp));
}

pub(super) fn stream_chunk(seq: u64, body_b64: &str) -> EntryStreamFrame {
    EntryStreamFrame {
        v: 1,
        kind: StreamKind::Chunk,
        seq,
        body_b64: Some(body_b64.to_owned()),
        code: None,
    }
}

#[test]
fn stream_frames_round_trip_each_kind_and_refuse_a_bad_shape() {
    let chunk = stream_chunk(0, "aGk=");
    let text = serde_json::to_value(&chunk).expect("the frame serializes");
    assert_eq!(text["kind"], "chunk");
    assert_eq!(text["body_b64"], "aGk=");
    assert!(text.get("code").is_none(), "chunk carries no code member");
    let read: EntryStreamFrame = serde_json::from_value(text).expect("the frame reads");
    assert_eq!(read, chunk);
    assert_eq!(read.validate(), Ok(()));

    let end = EntryStreamFrame {
        v: 1,
        kind: StreamKind::End,
        seq: 1,
        body_b64: None,
        code: None,
    };
    let text = serde_json::to_value(&end).expect("the frame serializes");
    assert_eq!(text["kind"], "end");
    assert!(text.get("body_b64").is_none());
    assert!(text.get("code").is_none());
    let read: EntryStreamFrame = serde_json::from_value(text).expect("the frame reads");
    assert_eq!(read, end);
    assert_eq!(read.validate(), Ok(()));

    let error = EntryStreamFrame {
        v: 1,
        kind: StreamKind::Error,
        seq: 2,
        body_b64: None,
        code: Some("upstream_closed".to_owned()),
    };
    let text = serde_json::to_value(&error).expect("the frame serializes");
    assert_eq!(text["kind"], "error");
    assert_eq!(text["code"], "upstream_closed");
    assert!(text.get("body_b64").is_none());
    let read: EntryStreamFrame = serde_json::from_value(text).expect("the frame reads");
    assert_eq!(read, error);
    assert_eq!(read.validate(), Ok(()));

    let mut chunk_with_code = chunk.clone();
    chunk_with_code.code = Some("nope".to_owned());
    assert_eq!(chunk_with_code.validate(), Err(EntryCallError::Malformed));

    let mut chunk_without_body = chunk.clone();
    chunk_without_body.body_b64 = None;
    assert_eq!(
        chunk_without_body.validate(),
        Err(EntryCallError::Malformed)
    );

    let mut end_with_body = end.clone();
    end_with_body.body_b64 = Some("aGk=".to_owned());
    assert_eq!(end_with_body.validate(), Err(EntryCallError::Malformed));

    let mut error_with_body = error.clone();
    error_with_body.body_b64 = Some("aGk=".to_owned());
    assert_eq!(error_with_body.validate(), Err(EntryCallError::Malformed));

    let mut error_without_code = error.clone();
    error_without_code.code = None;
    assert_eq!(
        error_without_code.validate(),
        Err(EntryCallError::Malformed)
    );

    let mut wrong_version = chunk.clone();
    wrong_version.v = 2;
    assert_eq!(wrong_version.validate(), Err(EntryCallError::Malformed));
}

#[test]
fn a_stream_chunk_at_the_chunk_cap_validates_and_one_over_refuses() {
    let mut chunk = stream_chunk(0, "");
    let base = serde_json::to_vec(&chunk)
        .expect("the frame serializes")
        .len();
    let pad = MAX_ENTRY_STREAM_CHUNK_BYTES - base;
    chunk.body_b64 = Some("a".repeat(pad));
    assert_eq!(
        serde_json::to_vec(&chunk)
            .expect("the frame serializes")
            .len(),
        MAX_ENTRY_STREAM_CHUNK_BYTES
    );
    assert_eq!(chunk.validate(), Ok(()));

    chunk.body_b64 = Some("a".repeat(pad + 1));
    assert_eq!(chunk.validate(), Err(EntryCallError::Malformed));
}

#[test]
fn a_stream_frame_seq_is_a_single_frame_u64_shape() {
    for bad_seq in [json!(-1), json!(1.5), json!("0")] {
        let text = json!({
            "v": 1, "kind": "chunk", "seq": bad_seq, "body_b64": "aGk=",
        });
        assert!(
            serde_json::from_value::<EntryStreamFrame>(text).is_err(),
            "seq {bad_seq} is not a u64 frame shape"
        );
    }
    for good_seq in [0u64, u64::MAX] {
        let frame = stream_chunk(good_seq, "aGk=");
        assert_eq!(frame.validate(), Ok(()));
    }
}

#[test]
fn a_stream_up_frame_round_trips_and_refuses_over_cap_unknown_or_bad_version() {
    let up = EntryStreamUp {
        v: 1,
        body: json!({"keyframe": true}),
    };
    let text = serde_json::to_value(&up).expect("the up frame serializes");
    let read: EntryStreamUp = serde_json::from_value(text).expect("the up frame reads");
    assert_eq!(read, up);
    assert_eq!(read.validate(), Ok(()));

    let mut wrong_version = up.clone();
    wrong_version.v = 2;
    assert_eq!(wrong_version.validate(), Err(EntryCallError::Malformed));

    let over = EntryStreamUp {
        v: 1,
        body: json!({"x": "a".repeat(MAX_ENTRY_STREAM_UP_BYTES)}),
    };
    assert_eq!(over.validate(), Err(EntryCallError::Malformed));

    assert!(
        serde_json::from_value::<EntryStreamUp>(json!({"v": 1, "body": {}, "surprise": true}))
            .is_err()
    );
}

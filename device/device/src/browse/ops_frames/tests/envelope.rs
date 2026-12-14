//! The ops.frames.v1 message shape.

use super::*;

#[test]
fn frame_message_schema_matches_the_contract() {
    let message =
        FrameEnvelope::new(frame(1, 4096), FallbackTier::WebCodecsH264, None, None).into_value();
    let f = &message["frame"];
    for key in [
        "frame_id", "ts", "seq", "keyframe", "gen", "w", "h", "codec", "bytes", "data",
    ] {
        assert!(!f[key].is_null(), "missing frame.{key}");
    }
    assert_eq!(f["w"], 1920);
    assert_eq!(f["h"], 1080);
    assert_eq!(f["codec"], "h264");
    assert_eq!(f["bytes"], 4096);
    assert_eq!(message["transport"], "webcodecs-h264");
    assert_eq!(message["label"], "live · WebCodecs H.264");
    assert!(message.get("gap").is_none());
    assert!(message.get("degraded").is_none());
    assert!(message.get("empty_state").is_none());
}

#[test]
fn a_sequence_discontinuity_is_an_explicit_gap_not_a_silent_skip() {
    let mut budget = FrameBudget::new(FallbackTier::WsJpeg);
    budget.evaluate(100, 0, 1);
    match budget.evaluate(100, 0, 5) {
        FrameDecision::Accepted { gap: Some(gap) } => {
            assert_eq!((gap.from_seq, gap.to_seq, gap.count), (2, 4, 3));
            assert_eq!(gap.reason, "frame-gap");
        }
        other => panic!("expected an explicit gap, got {other:?}"),
    }
}

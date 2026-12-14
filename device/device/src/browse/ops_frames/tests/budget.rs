//! The encoded ceiling, the RSS guard and the in-flight rings.

use super::*;

#[test]
fn encoded_ceiling_is_exact_and_an_overrun_is_a_labelled_gap() {
    let mut budget = FrameBudget::new(FallbackTier::WebCodecsH264);
    assert_eq!(
        budget.evaluate(ENCODED_FRAME_CEILING_BYTES, 0, 1),
        FrameDecision::Accepted { gap: None }
    );
    match budget.evaluate(ENCODED_FRAME_CEILING_BYTES + 1, 0, 2) {
        FrameDecision::Dropped { gap, degraded } => {
            assert_eq!(gap.reason, "frame-overrun");
            assert_eq!(gap.from_seq, 2);
            assert_eq!(gap.to_seq, 2);
            assert_eq!(degraded.reason, "encoded-frame-ceiling");
            assert_eq!(degraded.transport, "ws-h264-annexb");
        }
        other => panic!("expected a labelled drop, got {other:?}"),
    }
    assert_eq!(budget.dropped(), 1);
    assert_eq!(budget.tier(), FallbackTier::WsH264AnnexB);
}

#[test]
fn rss_guard_trips_before_a_new_frame_is_admitted() {
    let mut budget = FrameBudget::new(FallbackTier::WebCodecsH264);
    assert_eq!(
        budget.evaluate(1, RSS_GUARD_BYTES - 1, 1),
        FrameDecision::Accepted { gap: None }
    );
    let decision = budget.evaluate(2, RSS_GUARD_BYTES, 2);
    assert!(matches!(
        decision,
        FrameDecision::Dropped { gap, degraded }
            if gap.reason == "rss-guard" && degraded.reason == "memory-pressure"
    ));
}

#[test]
fn in_flight_rings_are_bounded_without_an_fps_cap() {
    let mut budget = FrameBudget::new(FallbackTier::WebCodecsH264);
    for seq in 1..=MAX_ENCODED_IN_FLIGHT as u64 {
        assert!(matches!(
            budget.evaluate(1024, 0, seq),
            FrameDecision::Accepted { gap: None }
        ));
    }
    assert!(matches!(
        budget.evaluate(1024, 0, MAX_ENCODED_IN_FLIGHT as u64 + 1),
        FrameDecision::Dropped { gap, .. } if gap.reason == "encoded-ring-full"
    ));
    budget.release_encoded();
    // The dropped frame's seq was recorded; a later jump still produces an explicit gap.
    assert!(matches!(
        budget.evaluate(1024, 0, MAX_ENCODED_IN_FLIGHT as u64 + 4),
        FrameDecision::Accepted { gap: Some(_) }
    ));
    for _ in 0..MAX_DECODED_IN_FLIGHT {
        assert!(budget.reserve_decoded());
    }
    assert!(!budget.reserve_decoded());
    budget.release_decoded();
    assert!(budget.reserve_decoded());
}

#[test]
fn a_dropped_frame_publishes_both_gap_and_degraded_reason() {
    let mut budget = FrameBudget::new(FallbackTier::WebCodecsH264);
    let decision = budget.evaluate(ENCODED_FRAME_CEILING_BYTES + 1, 0, 1);
    let (gap, degraded) = match decision {
        FrameDecision::Dropped { gap, degraded } => (gap, degraded),
        other => panic!("expected a drop, got {other:?}"),
    };
    let message = FrameEnvelope::gap(FallbackTier::WsH264AnnexB, gap, degraded).into_value();
    assert_eq!(message["gap"]["reason"], "frame-overrun");
    assert_eq!(message["degraded"]["reason"], "encoded-frame-ceiling");
    assert_eq!(message["transport"], "ws-h264-annexb");
    assert_eq!(message["frame"]["bytes"], 0);
}
